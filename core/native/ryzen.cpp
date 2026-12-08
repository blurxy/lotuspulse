// Built against AMD's separately supplied Monitoring SDK 3.1 headers.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shlobj.h>
#include <string>
#include <vector>
#include <memory>
#include "GlobalDef.h"
#include "IPlatform.h"
#include "IDeviceManager.h"
#include "ICPUEx.h"

struct Reader {
    HMODULE module = nullptr;
    IPlatform* platform = nullptr;
    ICPUEx* cpu = nullptr;
    ~Reader() {
        if (platform) platform->UnInit();
        if (module) FreeLibrary(module);
    }
};

static bool driver_running() {
    auto scm = OpenSCManagerW(nullptr, nullptr, SC_MANAGER_CONNECT);
    if (!scm) return false;
    auto service = OpenServiceW(scm, RM_DRIVER_NAME, SERVICE_QUERY_STATUS);
    CloseServiceHandle(scm);
    if (!service) return false;
    SERVICE_STATUS status{};
    bool ready = QueryServiceStatus(service, &status) && status.dwCurrentState == SERVICE_RUNNING;
    CloseServiceHandle(service);
    return ready;
}

// Bundled CNext versions have a separate ABI despite sharing the DLL filename.
static bool matches_headers(const std::wstring& path) {
    DWORD ignored = 0;
    DWORD bytes = GetFileVersionInfoSizeW(path.c_str(), &ignored);
    if (!bytes || bytes > 1024 * 1024) return false;
    std::vector<BYTE> data(bytes);
    VS_FIXEDFILEINFO* version = nullptr;
    UINT size = 0;
    return GetFileVersionInfoW(path.c_str(), 0, bytes, data.data()) &&
        VerQueryValueW(data.data(), L"\\", reinterpret_cast<void**>(&version), &size) &&
        size >= sizeof(*version) && version->dwFileVersionMS == MAKELONG(1, 3);
}

extern "C" Reader* lotus_ryzen_open() noexcept {
    try {
        if (!driver_running()) return nullptr;
        PWSTR files = nullptr;
        if (FAILED(SHGetKnownFolderPath(FOLDERID_ProgramFiles, 0, nullptr, &files))) return nullptr;
        std::unique_ptr<wchar_t, decltype(&CoTaskMemFree)> owned(files, &CoTaskMemFree);
        std::wstring root = std::wstring(files) + L"\\AMD\\";
        for (auto relative : {L"RyzenMasterMonitoringSDK\\bin\\Platform.dll",
                              L"RyzenMaster\\bin\\Platform.dll", L"CNext\\CNext\\Platform.dll",
                              L"Performance Profile Client\\Platform.dll"}) {
            auto path = root + relative;
            if (!matches_headers(path)) continue;
            auto reader = std::make_unique<Reader>();
            reader->module = LoadLibraryExW(path.c_str(), nullptr,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
            if (!reader->module) continue;
            using PlatformEntry = IPlatform& (__stdcall*)();
            auto entry = reinterpret_cast<PlatformEntry>(GetProcAddress(reader->module, "GetPlatform"));
            if (!entry) continue;
            auto& platform = entry();
            if (!platform.Init()) continue;
            reader->platform = &platform;
            reader->cpu = static_cast<ICPUEx*>(platform.GetIDeviceManager().GetDevice(dtCPU, 0));
            if (reader->cpu) return reader.release();
        }
    } catch (...) {}
    return nullptr;
}

extern "C" double lotus_ryzen_read(Reader* reader) noexcept {
    try {
        CPUParameters sample{};
        if (reader && reader->cpu->GetCPUParameters(sample) == 0) return sample.dTemperature;
    } catch (...) {}
    return 0.0;
}

extern "C" void lotus_ryzen_close(Reader* reader) noexcept { delete reader; }
