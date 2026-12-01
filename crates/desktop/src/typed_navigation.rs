//! Address aliases and path recognition. A shell alias only identifies a destination.
use crate::TabKind;
use fm_platform_windows::shell_commands::features::known_locations::Folder;
use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AddressPage {
    Recycle,
    Home,
    Settings,
}

impl AddressPage {
    pub(crate) fn of(kind: TabKind) -> Option<Self> {
        match kind {
            TabKind::Home => Some(Self::Home),
            TabKind::Recycle => Some(Self::Recycle),
            TabKind::Settings => Some(Self::Settings),
            _ => None,
        }
    }

    pub(crate) fn caption(self) -> &'static str {
        fm_settings::localization::tr(match self {
            Self::Home => "主页",
            Self::Recycle => "回收站",
            Self::Settings => "设置",
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AddressTarget {
    Page(AddressPage),
    Known(Folder),
    UnknownShellLocation,
    Path,
}

pub(crate) fn address_target(input: &str) -> AddressTarget {
    use AddressTarget::*;
    let name = unquote(input.trim());
    let normalized = name.to_ascii_lowercase();
    let alias = normalized.strip_prefix("shell:").map(str::trim);
    let key = alias.unwrap_or(&normalized);
    match key {
        "home" | "quick access" | "quickaccess" | "this pc" | "computer" | "mycomputerfolder"
        | "主页" | "首頁" | "主頁" | "此电脑" | "本机" | "本機" | "快速访问" | "快速存取"
        | "ホーム" | "クイック アクセス" | "pc" => Page(AddressPage::Home),
        "recycle bin" | "recyclebinfolder" | "回收站" | "資源回收筒" | "資源回收桶"
        | "回收桶" | "ごみ箱" | "ゴミ箱" | "::{645ff040-5081-101b-9f08-00aa002f954e}"
        => Page(AddressPage::Recycle),
        "settings" | "setting" | "设置" | "設定" | "設置" => Page(AddressPage::Settings),
        "desktop" | "桌面" | "デスクトップ" => Known(Folder::Desktop),
        "download" | "downloads" | "下载" | "下載" | "ダウンロード" => Known(Folder::Downloads),
        "personal" | "documents" | "my documents" | "文档" | "我的文档" | "文件" | "我的文件"
        | "ドキュメント" => Known(Folder::Documents),
        "pictures" | "my pictures" | "图片" | "圖片" | "ピクチャ" => Known(Folder::Pictures),
        "music" | "my music" | "音乐" | "音樂" | "ミュージック" => Known(Folder::Music),
        "videos" | "my video" | "视频" | "影片" | "視訊" | "ビデオ" => Known(Folder::Videos),
        "~" | "profile" | "userprofile" | "usersfilesfolder" | "用户文件夹" | "使用者資料夾"
        | "ユーザーフォルダー" => Known(Folder::Profile),
        "public" | "公共文件夹" | "公用資料夾" | "パブリック" => Known(Folder::Public),
        "startup" | "startup folder" | "启动" | "启动文件夹" | "启动项" | "开机启动" | "啟動" | "啟動資料夾" | "開機啟動"
        | "スタートアップ" | "スタートアップ フォルダー" | "スタートアップフォルダー" => Known(Folder::Startup),
        "common startup" | "commonstartup" | "all users startup" | "公共启动" | "所有用户的启动文件夹"
        | "公用啟動" | "すべてのユーザーのスタートアップ" => Known(Folder::CommonStartup),
        "start" | "start menu" | "startmenu" | "开始" | "开始菜单" | "開始" | "開始功能表" | "スタート"
        | "スタート メニュー" | "スタートメニュー" => Known(Folder::StartMenu),
        "common start menu" | "公共开始菜单" | "公用開始功能表" | "共通スタート メニュー"
        => Known(Folder::CommonStartMenu),
        "programs" | "开始菜单程序" | "開始功能表程式" | "プログラム" => Known(Folder::Programs),
        "common programs" | "公共开始菜单程序" | "公用開始功能表程式" | "共通プログラム"
        => Known(Folder::CommonPrograms),
        "appdata" | "roaming appdata" | "roamingappdata" => Known(Folder::RoamingAppData),
        "local appdata" | "localappdata" => Known(Folder::LocalAppData),
        "common appdata" | "programdata" => Known(Folder::ProgramData),
        "recent" | "recent items" | "最近使用的项目" | "最近使用的項目" | "最近使った項目"
        => Known(Folder::Recent),
        "sendto" | "send to" | "发送到" | "傳送到" | "送る" => Known(Folder::SendTo),
        "templates" | "模板" | "範本" | "テンプレート" => Known(Folder::Templates),
        "windows" => Known(Folder::Windows),
        "system" | "system32" => Known(Folder::System),
        _ if alias.is_some() => UnknownShellLocation,
        _ => Path,
    }
}

fn unquote(raw: &str) -> &str {
    raw.strip_prefix('"').and_then(|value| value.strip_suffix('"')).unwrap_or(raw)
}

pub(crate) fn quick_path(input: &str) -> Option<&Path> {
    let raw = unquote(input.trim());
    // Incomplete input may still be edited. Never treat a relative name,
    // a URL, or a device path as a file-search navigation command.
    if raw.chars().any(|c| c.is_control() || matches!(c, '"' | '*' | '|' | '<' | '>'))
        || raw.starts_with(r"\\.\") || raw.starts_with(r"\\?\") || raw.contains('?') {
        return None;
    }
    let path = Path::new(raw);
    path.is_absolute().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_windows_paths_and_address_aliases_are_unambiguous() {
        use AddressTarget::*;
        for input in [" 回收站 ", "資源回收筒", "ごみ箱", "Recycle Bin", "SHELL:RecycleBinFolder"] {
            assert_eq!(address_target(input), Page(AddressPage::Recycle), "{input}");
        }
        for input in [" 设置 ", "設定", "設置", "Setting", "SETTINGS", r#""shell:Settings""#] {
            assert_eq!(address_target(input), Page(AddressPage::Settings), "{input}");
        }
        for input in ["主页", "首頁", "ホーム", "Home", "shell:MyComputerFolder"] {
            assert_eq!(address_target(input), Page(AddressPage::Home), "{input}");
        }
        for input in ["启动", "啟動資料夾", "スタートアップ", "Startup", r#""shell:Startup""#] {
            assert_eq!(address_target(input), Known(Folder::Startup), "{input}");
        }
        for input in ["开始", "開始功能表", "スタート メニュー", "shell:Start Menu"] {
            assert_eq!(address_target(input), Known(Folder::StartMenu), "{input}");
        }
        assert_eq!(address_target("shell:Common Startup"), Known(Folder::CommonStartup));
        assert_eq!(address_target("shell:Personal"), Known(Folder::Documents));
        assert_eq!(address_target("ダウンロード"), Known(Folder::Downloads));
        assert_eq!(address_target("shell:not-a-location"), UnknownShellLocation);
        for input in [r".\启动", r"C:\Downloads", r"%APPDATA%\Microsoft", "my startup folder"] {
            assert_eq!(address_target(input), Path, "{input}");
        }
        assert!(quick_path(r#""C:\合成 资料\项目 日志.txt""#).is_some());
        assert!(quick_path(r"\\host\share\folder").is_some());
        for text in [r"D:file.txt", "report.txt", "https://example.com", r"\\.\PhysicalDrive0", r"C:\*.zip"] {
            assert!(quick_path(text).is_none(), "{text}");
        }
    }
}
