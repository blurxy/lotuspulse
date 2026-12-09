// Built against AMD's separately supplied Monitoring SDK 3.1 headers.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shlobj.h>
#include <cmath>
#include <new>
#include <string>
#include <vector>
#include <memory>
#include "GlobalDef.h"
#include "IPlatform.h"
#include "IDeviceManager.h"
#include "ICPUEx.h"

using PlatformEntry = IPlatform& (__stdcall*)();

// These values are shared with the Rust Stage and Metrics types.
enum class Stage : unsigned {
    Version = 1, Driver, Load, Platform, Init, DeviceManager, Device, Read, Uninit, Unload
};

struct Reader {
    std::wstring platform_dll;
    HMODULE module = nullptr;
    IPlatform* platform = nullptr;
    bool initialized = false;
    IDeviceManager* manager = nullptr;
    ICPUEx* cpu = nullptr;
};

struct Metrics {
    double temperature;
    double package_power;
    double peak_clock;
    unsigned source;
};

static int win32_status() {
    const auto code = GetLastError();
    return code ? static_cast<int>(code) : 1;
}

static int check_driver() {
    auto scm = OpenSCManagerW(nullptr, nullptr, SC_MANAGER_CONNECT);
    if (!scm) return win32_status();
    auto service = OpenServiceW(scm, RM_DRIVER_NAME, SERVICE_QUERY_STATUS);
    const int open_status = service ? 0 : win32_status();
    CloseServiceHandle(scm);
    if (!service) return open_status;
    SERVICE_STATUS status{};
    const int result = QueryServiceStatus(service, &status)
        ? (status.dwCurrentState == SERVICE_RUNNING ? 0 : ERROR_SERVICE_NOT_ACTIVE)
        : win32_status();
    CloseServiceHandle(service);
    return result;
}

// The SDK uses a C++ ABI. Match both installed libraries to the build's headers.
static bool matches_headers(const std::wstring& path) {
    DWORD ignored = 0;
    DWORD bytes = GetFileVersionInfoSizeW(path.c_str(), &ignored);
    if (!bytes || bytes > 1024 * 1024) return false;
    std::vector<BYTE> data(bytes);
    VS_FIXEDFILEINFO* version = nullptr;
    UINT size = 0;
    return GetFileVersionInfoW(path.c_str(), 0, bytes, data.data()) &&
        VerQueryValueW(data.data(), L"\\", reinterpret_cast<void**>(&version), &size) &&
        version && size >= sizeof(*version) && version->dwFileVersionMS == MAKELONG(1, 3) &&
        version->dwFileVersionLS == MAKELONG(5478, 1);
}

static int check_version(Reader& reader) {
    PWSTR files = nullptr;
    const auto status = SHGetKnownFolderPath(FOLDERID_ProgramFiles, 0, nullptr, &files);
    std::unique_ptr<wchar_t, decltype(&CoTaskMemFree)> owned(files, &CoTaskMemFree);
    if (FAILED(status)) return status;
    const auto bin = std::wstring(files) + L"\\AMD\\RyzenMasterMonitoringSDK\\bin";
    reader.platform_dll = bin + L"\\Platform.dll";
    return matches_headers(reader.platform_dll) && matches_headers(bin + L"\\Device.dll") ? 0 : 1;
}

static bool valid_temperature(double c) {
    return std::isfinite(c) && c > 0.0 && c <= 125.0;
}

extern "C" unsigned lotus_ryzen_select_temperature(double package, const double* cores,
    unsigned length, double* selected) noexcept {
    *selected = 0.0;
    if (valid_temperature(package)) {
        *selected = package;
        return 1;
    }
    if (cores) {
        for (unsigned index = 0; index < length; ++index) {
            const double core = cores[index];
            if (valid_temperature(core) && core > *selected) *selected = core;
        }
    }
    return *selected > 0.0 ? 2 : 0;
}

static int run_stage(Stage stage, Reader& reader, Metrics& out) {
    switch (stage) {
    case Stage::Version:
        return check_version(reader);
    case Stage::Driver:
        return check_driver();
    case Stage::Load:
        // DLL_LOAD_DIR alone excludes System32, so the SDK's VC runtime, MSVCP140 and
        // NETAPI32 dependencies fail with ERROR_MOD_NOT_FOUND (126) in a process that has
        // not already loaded them. Search the SDK directory, then System32 only.
        reader.module = LoadLibraryExW(reader.platform_dll.c_str(), nullptr,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
        return reader.module ? 0 : win32_status();
    case Stage::Platform: {
        const auto entry = reinterpret_cast<PlatformEntry>(GetProcAddress(reader.module, "GetPlatform"));
        if (!entry) return win32_status();
        reader.platform = &entry();
        return 0;
    }
    case Stage::Init:
        reader.initialized = reader.platform->Init();
        return reader.initialized ? 0 : 1;
    case Stage::DeviceManager:
        reader.manager = &reader.platform->GetIDeviceManager();
        return 0;
    case Stage::Device:
        reader.cpu = static_cast<ICPUEx*>(reader.manager->GetDevice(dtCPU, 0));
        return reader.cpu ? 0 : 1;
    case Stage::Read: {
        CPUParameters sample{};
        const auto result = reader.cpu->GetCPUParameters(sample);
        if (result != 0) return result;
        // Keep reads from SDK-owned memory inside the same SEH boundary as the call.
        out.source = lotus_ryzen_select_temperature(sample.dTemperature,
            sample.stFreqData.dCurrentTemp, sample.stFreqData.uLength, &out.temperature);
        out.package_power = sample.fPPTValue;
        out.peak_clock = sample.dPeakSpeed;
        return 0;
    }
    case Stage::Uninit:
        if (!reader.initialized) return 0;
        reader.initialized = false;
        return reader.platform->UnInit() ? 0 : 1;
    case Stage::Unload:
        if (!reader.module) return 0;
        return FreeLibrary(reader.module) ? 0 : win32_status();
    }
    return ERROR_INVALID_PARAMETER;
}

static int run_cpp(Stage stage, Reader& reader, Metrics& out) noexcept {
    try {
        return run_stage(stage, reader, out);
    } catch (...) {
        return ERROR_UNHANDLED_EXCEPTION;
    }
}

static LONG record_exception(EXCEPTION_POINTERS* info, DWORD* code) {
    *code = info->ExceptionRecord->ExceptionCode;
    return EXCEPTION_EXECUTE_HANDLER;
}

// Keep C++ objects and unwinding outside this frame so /EHsc can be used with SEH.
extern "C" int lotus_ryzen_stage(unsigned stage, Reader* reader, Metrics* out,
    DWORD* exception) noexcept {
    *exception = 0;
    __try {
        return run_cpp(static_cast<Stage>(stage), *reader, *out);
    } __except (record_exception(GetExceptionInformation(), exception)) {
        return 1;
    }
}

extern "C" Reader* lotus_ryzen_create() noexcept { return new (std::nothrow) Reader; }
extern "C" void lotus_ryzen_destroy(Reader* reader) noexcept { delete reader; }
