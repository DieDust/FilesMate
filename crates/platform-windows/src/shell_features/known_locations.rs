//! Resolve named filesystem locations using the current user's Windows settings.
use super::{known_folder, known_folder_with_flags};
use std::path::PathBuf;
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms,
    FOLDERID_CommonStartMenu,
    FOLDERID_CommonStartup,
    FOLDERID_Desktop,
    FOLDERID_Documents,
    FOLDERID_Downloads,
    FOLDERID_LocalAppData,
    FOLDERID_Music,
    FOLDERID_Pictures,
    FOLDERID_Profile,
    FOLDERID_ProgramData,
    FOLDERID_Programs,
    FOLDERID_Public,
    FOLDERID_Recent,
    FOLDERID_RoamingAppData,
    FOLDERID_SendTo,
    FOLDERID_StartMenu,
    FOLDERID_Startup,
    FOLDERID_System,
    FOLDERID_Templates,
    FOLDERID_Videos,
    FOLDERID_Windows,
    KF_FLAG_DONT_VERIFY,
};
use windows::core::GUID;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Folder {
    Desktop,
    Downloads,
    Documents,
    Pictures,
    Music,
    Videos,
    Profile,
    Public,
    Startup,
    CommonStartup,
    StartMenu,
    CommonStartMenu,
    Programs,
    CommonPrograms,
    RoamingAppData,
    LocalAppData,
    ProgramData,
    Recent,
    SendTo,
    Templates,
    Windows,
    System,
}

impl Folder {
    pub fn resolve(self) -> Result<PathBuf, String> {
        known_folder(&self.id())
    }

    /// Current per-user mapping for presentation. Opening it still validates the directory.
    pub fn registered_path(self) -> Result<PathBuf, String> {
        known_folder_with_flags(&self.id(), KF_FLAG_DONT_VERIFY)
    }

    fn id(self) -> GUID {
        match self {
            Self::Desktop => FOLDERID_Desktop,
            Self::Downloads => FOLDERID_Downloads,
            Self::Documents => FOLDERID_Documents,
            Self::Pictures => FOLDERID_Pictures,
            Self::Music => FOLDERID_Music,
            Self::Videos => FOLDERID_Videos,
            Self::Profile => FOLDERID_Profile,
            Self::Public => FOLDERID_Public,
            Self::Startup => FOLDERID_Startup,
            Self::CommonStartup => FOLDERID_CommonStartup,
            Self::StartMenu => FOLDERID_StartMenu,
            Self::CommonStartMenu => FOLDERID_CommonStartMenu,
            Self::Programs => FOLDERID_Programs,
            Self::CommonPrograms => FOLDERID_CommonPrograms,
            Self::RoamingAppData => FOLDERID_RoamingAppData,
            Self::LocalAppData => FOLDERID_LocalAppData,
            Self::ProgramData => FOLDERID_ProgramData,
            Self::Recent => FOLDERID_Recent,
            Self::SendTo => FOLDERID_SendTo,
            Self::Templates => FOLDERID_Templates,
            Self::Windows => FOLDERID_Windows,
            Self::System => FOLDERID_System,
        }
    }
}
