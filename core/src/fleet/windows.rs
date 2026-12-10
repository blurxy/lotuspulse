use crate::wide;
use serde::Deserialize;
use std::{
    env,
    fs::{File, OpenOptions},
    io,
    mem::{offset_of, size_of},
    net::{IpAddr, SocketAddr},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, AsRawSocket, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::Stdio,
    ptr::null_mut,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpSocket, windows::named_pipe::ClientOptions},
    time::timeout,
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, ERROR_NOT_FOUND, LocalFree},
    NetworkManagement::IpHelper::{
        ConvertInterfaceAliasToLuid, GetUnicastIpAddressEntry, MIB_UNICASTIPADDRESS_ROW,
    },
    Networking::WinSock::{
        AF_INET, AF_INET6, IN_ADDR, IN_ADDR_0, IN6_ADDR, IN6_ADDR_0, SO_EXCLUSIVEADDRUSE,
        SOCKADDR_IN, SOCKADDR_IN6, SOL_SOCKET, WSAGetLastError, setsockopt,
    },
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER,
        Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetTokenInformation, INHERIT_ONLY_ACE,
        IsValidAcl, IsValidSid, IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        PSID, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER, TokenUser,
        WinBuiltinAdministratorsSid, WinLocalSystemSid,
    },
    Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, GetDiskFreeSpaceExW,
    },
    System::{
        SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE},
        Threading::{CREATE_NO_WINDOW, GetCurrentProcess, OpenProcessToken},
    },
};

const PIPE: &str = r"\\.\pipe\ProtectedPrefix\Administrators\Tailscale\tailscaled";
const WHOIS_CAP: u64 = 32 * 1024;

pub(super) fn listen(bind: SocketAddr) -> io::Result<TcpListener> {
    let socket = if bind.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    let enabled = 1_i32;
    let status = unsafe {
        setsockopt(
            socket.as_raw_socket() as usize,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            std::ptr::addr_of!(enabled).cast(),
            size_of::<i32>() as i32,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    socket.bind(bind)?;
    socket.listen(128)
}

pub(super) async fn connect(address: SocketAddr) -> io::Result<tokio::net::TcpStream> {
    use windows_sys::Win32::{
        NetworkManagement::IpHelper::ConvertInterfaceLuidToIndex,
        Networking::WinSock::{IP_UNICAST_IF, IPPROTO_IP, IPPROTO_IPV6, IPV6_UNICAST_IF},
    };
    #[cfg(any(test, all(debug_assertions, feature = "fleet-qa")))]
    if address.ip().is_loopback() {
        return tokio::net::TcpStream::connect(address).await;
    }
    let mut luid = Default::default();
    let mut index = 0;
    let status = unsafe { ConvertInterfaceAliasToLuid(wide("Tailscale").as_ptr(), &mut luid) };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let status = unsafe { ConvertInterfaceLuidToIndex(&luid, &mut index) };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    if index == 0 {
        return Err(io::Error::other("missing Tailscale interface"));
    }
    // Winsock requires network byte order for the IPv4 index and host order for IPv6.
    let (socket, level, option, index) = if address.is_ipv4() {
        (
            TcpSocket::new_v4()?,
            IPPROTO_IP,
            IP_UNICAST_IF,
            index.to_be(),
        )
    } else {
        (TcpSocket::new_v6()?, IPPROTO_IPV6, IPV6_UNICAST_IF, index)
    };
    if unsafe {
        setsockopt(
            socket.as_raw_socket() as usize,
            level,
            option,
            std::ptr::addr_of!(index).cast(),
            size_of::<u32>() as i32,
        )
    } != 0
    {
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    socket.connect(address).await
}

pub(super) fn assigned_to_tailscale(ip: IpAddr) -> io::Result<bool> {
    let mut row = MIB_UNICASTIPADDRESS_ROW::default();
    let status =
        unsafe { ConvertInterfaceAliasToLuid(wide("Tailscale").as_ptr(), &mut row.InterfaceLuid) };
    // A missing alias can be reported as an invalid alias by Windows.
    if matches!(
        status,
        ERROR_FILE_NOT_FOUND | ERROR_INVALID_PARAMETER | ERROR_NOT_FOUND
    ) {
        return Ok(false);
    }
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    match ip {
        IpAddr::V4(ip) => {
            row.Address.Ipv4 = SOCKADDR_IN {
                sin_family: AF_INET,
                sin_addr: IN_ADDR {
                    S_un: IN_ADDR_0 {
                        S_addr: u32::from_ne_bytes(ip.octets()),
                    },
                },
                ..Default::default()
            };
        }
        IpAddr::V6(ip) => {
            row.Address.Ipv6 = SOCKADDR_IN6 {
                sin6_family: AF_INET6,
                sin6_addr: IN6_ADDR {
                    u: IN6_ADDR_0 { Byte: ip.octets() },
                },
                ..Default::default()
            };
        }
    }
    match unsafe { GetUnicastIpAddressEntry(&mut row) } {
        0 => Ok(true),
        ERROR_FILE_NOT_FOUND | ERROR_NOT_FOUND => Ok(false),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

pub(super) fn c_disk_used_pct() -> Option<f64> {
    let (mut total, mut free) = (0, 0);
    let ok =
        unsafe { GetDiskFreeSpaceExW(wide("C:\\").as_ptr(), null_mut(), &mut total, &mut free) };
    (ok != 0)
        .then(|| super::disk_used_pct(Some(free as f64), Some(total as f64)))
        .flatten()
}

pub(super) fn open_private_file(path: &Path) -> io::Result<File> {
    // Inspect and read the same handle, and deny concurrent write or delete opens.
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if file.metadata()?.file_attributes()
        & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
        != 0
        || !has_private_acl(&file)?
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "fleet.json must be a user-owned regular file with access limited to the user, SYSTEM and Administrators",
        ));
    }
    Ok(file)
}

struct Descriptor(PSECURITY_DESCRIPTOR);

impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

fn has_private_acl(file: &File) -> io::Result<bool> {
    // TOKEN_USER followed by its variable-length SID. The buffer is pointer-aligned.
    const USER_WORDS: usize =
        (size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize).div_ceil(size_of::<usize>());
    let mut user = [0_usize; USER_WORDS];
    let mut token = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut size = 0;
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            user.as_mut_ptr().cast(),
            size_of::<[usize; USER_WORDS]>() as u32,
            &mut size,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let user = unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid };

    let (mut owner, mut dacl) = (null_mut(), null_mut());
    let mut descriptor = Descriptor(null_mut());
    let code = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor.0,
        )
    };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    // These pointers are owned by the live descriptor; a null DACL grants everyone access.
    if owner.is_null()
        || dacl.is_null()
        || unsafe { EqualSid(owner, user) == 0 || IsValidAcl(dacl) == 0 }
    {
        return Ok(false);
    }
    for index in 0..u32::from(unsafe { (*dacl).AceCount }) {
        let mut ace = null_mut();
        if unsafe { GetAce(dacl, index, &mut ace) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
            continue;
        }
        match u32::from(header.AceType) {
            ACCESS_DENIED_ACE_TYPE => continue,
            ACCESS_ALLOWED_ACE_TYPE => {}
            // Fail closed for conditional or object-specific access grants.
            _ => return Ok(false),
        }
        let ace =
            unsafe { std::slice::from_raw_parts(ace.cast::<u8>(), usize::from(header.AceSize)) };
        let Some(sid) = ace.get(offset_of!(ACCESS_ALLOWED_ACE, SidStart)..) else {
            return Ok(false);
        };
        // A SID has an 8-byte header followed by a u32 per subauthority.
        if sid.len() < 8 || sid.len() < 8 + 4 * usize::from(sid[1]) {
            return Ok(false);
        }
        if !allowed_sid(sid.as_ptr().cast_mut().cast(), user) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn allowed_sid(sid: PSID, user: PSID) -> bool {
    unsafe {
        IsValidSid(sid) != 0
            && (EqualSid(sid, user) != 0
                || IsWellKnownSid(sid, WinLocalSystemSid) != 0
                || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0)
    }
}

#[derive(Deserialize)]
struct WhoIs {
    #[serde(rename = "Node")]
    node: Node,
}

#[derive(Deserialize)]
struct Node {
    #[serde(rename = "StableID")]
    stable_id: String,
}

pub(super) async fn whois(ip: IpAddr) -> Option<String> {
    let ip = ip.to_canonical();
    if !super::tailnet_ip(ip) {
        return None;
    }
    if let Ok(Ok(identity)) = timeout(Duration::from_millis(450), pipe_whois(ip)).await {
        return identity;
    }
    timeout(Duration::from_millis(1200), cli_whois(ip))
        .await
        .ok()
        .flatten()
}

async fn pipe_whois(ip: IpAddr) -> crate::Result<Option<String>> {
    // Tokio opens named pipes at the Identification impersonation level by default.
    let mut pipe = ClientOptions::new().open(PIPE)?;
    let request = format!(
        "GET /localapi/v0/whois?addr={ip} HTTP/1.0\r\nHost: local-tailscaled.sock\r\nConnection: close\r\n\r\n"
    );
    pipe.write_all(request.as_bytes()).await?;
    let mut bytes = Vec::new();
    pipe.take(WHOIS_CAP + 1).read_to_end(&mut bytes).await?;
    if bytes.len() as u64 > WHOIS_CAP {
        return Err("oversized LocalAPI response".into());
    }
    let mut headers = [httparse::EMPTY_HEADER; 24];
    let mut response = httparse::Response::new(&mut headers);
    let httparse::Status::Complete(start) = response.parse(&bytes)? else {
        return Err("incomplete LocalAPI response".into());
    };
    match response.code {
        Some(200)
            if !response
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("Transfer-Encoding")) =>
        {
            Ok(parse_identity(&bytes[start..]))
        }
        Some(404) => Ok(None),
        _ => Err("LocalAPI could not answer WhoIs".into()),
    }
}

async fn cli_whois(ip: IpAddr) -> Option<String> {
    let executable = PathBuf::from(env::var_os("ProgramFiles")?).join("Tailscale/tailscale.exe");
    let mut child = tokio::process::Command::new(executable)
        .args(["whois", "--json", &ip.to_string()])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()?
        .take(WHOIS_CAP + 1)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    if bytes.len() as u64 > WHOIS_CAP || !child.wait().await.ok()?.success() {
        return None;
    }
    parse_identity(&bytes)
}

fn parse_identity(bytes: &[u8]) -> Option<String> {
    let identity: WhoIs = serde_json::from_slice(bytes).ok()?;
    (!identity.node.stable_id.is_empty()).then_some(identity.node.stable_id)
}
