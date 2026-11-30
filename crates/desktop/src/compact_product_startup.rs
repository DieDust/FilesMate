//! Ordinary installed-product startup. Does not open, replace, or migrate settings.
//! The product index owns only its versioned sidecar beneath the resolved data path.
use std::path::PathBuf;
use fm_application::compact_product_owner::{Client,Config};

pub(crate) const INDEX_NAMESPACE:&str=fm_application::compact_product_owner::DIRECTORY;

pub(crate) fn enabled(args:&[String],explicit_compact:bool)->bool {
    !explicit_compact && !args.iter().any(|arg| matches!(arg.as_str(),"--sample-root"|"--sample-peer"))
}

pub(crate) fn configuration(profile:&fm_settings::profile_paths::Plan)->Config {
    Config {
        data_directory:profile.data_directory.clone(),
        protected_directories:vec![profile.settings_directory.clone(),profile.data_directory.clone()],
    }
}

/// Starts before DirectoryRuntime so it cannot accidentally spawn the old index worker.
/// Existing Store/Loaded remain with the ordinary preferences owner, unchanged.
pub(crate) fn start(profile:&fm_settings::profile_paths::Plan)->Result<Client,String> {
    fm_application::enable_product_foreground_retirement();
    let client=Client::start(configuration(profile))?;
    fm_application::configure_product_index(client.clone())?;
    Ok(client)
}

/// External search selection keeps the normal directory service but never opens old indices.
pub(crate) fn start_external()->Result<Client,String>{
 fm_application::enable_product_foreground_retirement();
 let client=Client::start_external_search_only()?;
 fm_application::configure_product_index(client.clone())?;
 Ok(client)
}

pub(crate) fn output_directory(data:&std::path::Path)->PathBuf {data.join(INDEX_NAMESPACE)}

#[cfg(test)]mod tests {
    use super::*;
    #[test]fn normal_launch_uses_product_without_experimental_flags(){
        assert!(enabled(&[],false));
        assert!(enabled(&["--installed".into(),"--open".into(),r"D:\Documents".into()],false));
    }
    #[test]fn explicit_compact_retains_its_independent_route(){
        assert!(!enabled(&[],true));
    }
    #[test]fn isolated_samples_never_start_product_index(){
        assert!(!enabled(&["--sample-root".into(),r"D:\fixture".into()],false));
        assert!(!enabled(&["--sample-peer".into()],false));
    }
    #[test]fn product_configuration_keeps_existing_profile_and_index_bytes(){
        let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root"))
            .join(format!("product-startup-profile-{}",std::process::id()));
        assert!(!base.exists());
        let settings=base.join("profile");let data=base.join("data");
        std::fs::create_dir_all(&settings).unwrap();std::fs::create_dir_all(data.join("search-v4")).unwrap();
        let settings_file=settings.join("settings.json");let old_index=data.join("search-v4").join("keep.bin");
        std::fs::write(&settings_file,b"existing preferences and bookmarks").unwrap();
        std::fs::write(&old_index,b"existing index bytes").unwrap();
        let profile=fm_settings::profile_paths::resolve(&std::env::current_exe().unwrap(),
            &fm_settings::profile_paths::Request{mode:fm_settings::profile_paths::RequestedMode::Auto,
            data_override:Some(data.clone()),settings_override:Some(settings.clone()),local_app_data:None}).unwrap();
        let config=configuration(&profile);
        assert_eq!(config.data_directory,data);
        assert_eq!(config.protected_directories,vec![settings,data.clone()]);
        assert_eq!(std::fs::read(settings_file).unwrap(),b"existing preferences and bookmarks");
        assert_eq!(std::fs::read(old_index).unwrap(),b"existing index bytes");
        assert!(!output_directory(&data).exists());
    }
    #[test]fn new_namespace_is_independent_of_old_index_and_settings(){
        let data=PathBuf::from(r"C:\Users\example\AppData\Local\FilesMate-Test-Beta-StartupP0\Profile");
        let result=output_directory(&data);
        assert_eq!(result.parent(),Some(data.as_path()));
        assert_eq!(result.file_name().unwrap(),INDEX_NAMESPACE);
        assert_ne!(result,data.join("search-v4"));
        assert_ne!(result,data.join("settings.json"));
    }
}
