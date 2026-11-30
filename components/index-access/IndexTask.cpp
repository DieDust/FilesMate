#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shellapi.h>
#include <string>
#include <vector>

static bool number(const wchar_t* value) {
    size_t length = wcslen(value);
    if (length == 0 || length > 20) return false;
    bool nonzero = false;
    for (size_t i = 0; i < length; ++i) {
        if (value[i] < L'0' || value[i] > L'9') return false;
        nonzero |= value[i] != L'0';
    }
    return nonzero;
}

static bool nonce(const wchar_t* value) {
    if (wcslen(value) != 32) return false;
    bool nonzero = false;
    for (size_t i = 0; i < 32; ++i) {
        wchar_t c = value[i];
        if (!((c >= L'0' && c <= L'9') || (c >= L'A' && c <= L'F') || (c >= L'a' && c <= L'f'))) return false;
        nonzero |= c != L'0';
    }
    return nonzero;
}

static int run(int count, wchar_t** args) {
    bool configure = count == 4 && (wcscmp(args[1], L"grant") == 0 || wcscmp(args[1], L"refresh") == 0 || wcscmp(args[1], L"revoke") == 0);
    if (!configure && (count != 9 || wcscmp(args[1], L"--scheduled-bootstrap") != 0 || !number(args[8]))) return 1;
    if (!number(args[2]) || !number(args[3])) return 1;
    if (!configure) {
        for (int i = 4; i <= 7; ++i) {
            if (!nonce(args[i])) return 1;
            for (int j = 4; j < i; ++j) if (_wcsicmp(args[j], args[i]) == 0) return 1;
        }
    }

    // Task Scheduler starts a native image from Program Files. Build the child
    // environment here, before loading .NET, so user CLR hooks are never inherited.
    wchar_t image[32768];
    DWORD imageLength = GetModuleFileNameW(nullptr, image, ARRAYSIZE(image));
    if (imageLength == 0 || imageLength >= ARRAYSIZE(image)) return 2;
    std::wstring directory(image, imageLength);
    auto separator = directory.find_last_of(L'\\');
    if (separator == std::wstring::npos) return 2;
    directory.resize(separator);
    std::wstring executable;
    if (configure) {
        const std::wstring expected = L"\\companions\\lertaro-live";
        if (directory.size() <= expected.size() ||
            _wcsicmp(directory.c_str() + directory.size() - expected.size(), expected.c_str()) != 0) return 2;
        std::wstring app = directory;
        for (int i = 0; i < 2; ++i) {
            auto parent = app.find_last_of(L'\\');
            if (parent == std::wstring::npos) return 2;
            app.resize(parent);
        }
        executable = app + L"\\FilesMate.IndexAccess.exe";
    } else executable = directory + L"\\FilesMate.Lertaro.LiveHost.exe";
    std::wstring command = L"\"" + executable + L"\" " + args[1];
    for (int i = 2; i < count; ++i) command += std::wstring(L" ") + args[i];

    wchar_t windows[MAX_PATH];
    UINT size = GetWindowsDirectoryW(windows, ARRAYSIZE(windows));
    if (size < 3 || size >= ARRAYSIZE(windows) || windows[1] != L':') return 2;
    std::wstring system(windows, size);
    std::wstring environment;
    for (const auto& variable : { L"Path=" + system + L"\\System32", L"SystemDrive=" + system.substr(0, 2),
                                  L"SystemRoot=" + system, L"TEMP=" + system + L"\\Temp",
                                  L"TMP=" + system + L"\\Temp", L"WINDIR=" + system }) {
        environment.append(variable);
        environment.push_back(L'\0');
    }
    environment.push_back(L'\0');

    STARTUPINFOW startup = {};
    startup.cb = sizeof(startup);
    PROCESS_INFORMATION process = {};
    if (!CreateProcessW(executable.c_str(), command.data(), nullptr, nullptr, FALSE,
        CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT, environment.data(), directory.c_str(), &startup, &process)) return 2;
    CloseHandle(process.hThread);
    DWORD result = 2;
    if (WaitForSingleObject(process.hProcess, INFINITE) == WAIT_OBJECT_0) GetExitCodeProcess(process.hProcess, &result);
    CloseHandle(process.hProcess);
    return static_cast<int>(result);
}

int WINAPI wWinMain(HINSTANCE, HINSTANCE, LPWSTR, int) {
    if (!SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)) return 2;
    int count = 0;
    auto args = CommandLineToArgvW(GetCommandLineW(), &count);
    if (!args) return 2;
    int result = run(count, args);
    LocalFree(args);
    return result;
}
