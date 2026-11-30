fn main() {
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "--fm-native-menu-host-v1") {
        std::process::exit(fm_platform_windows::shell_menu::helper_main());
    }
    std::process::exit(64);
}
