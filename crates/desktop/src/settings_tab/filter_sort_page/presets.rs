//! Optional real suffix categories. They enter the existing custom-category model.
use fm_settings::filter_sort_settings::Edit;
pub(super) struct CategoryPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub extensions: &'static str,
}
pub(super) const CATEGORIES: &[CategoryPreset] = &[
    CategoryPreset {
        id: "preset-video",
        name: "视频",
        extensions: "mp4 mkv mov avi webm m4v mpeg mpg",
    },
    CategoryPreset {
        id: "preset-audio",
        name: "音频",
        extensions: "mp3 flac wav aac m4a ogg opus aiff",
    },
    CategoryPreset {
        id: "preset-archives",
        name: "压缩包",
        extensions: "zip 7z rar tar gz bz2 xz",
    },
    CategoryPreset {
        id: "preset-code",
        name: "开发文件",
        extensions: "rs py js ts jsx tsx c cpp h cs java go html css json yaml toml sql",
    },
    CategoryPreset {
        id: "preset-fonts",
        name: "字体",
        extensions: "ttf otf woff woff2",
    },
    CategoryPreset {
        id: "preset-design",
        name: "设计源文件",
        extensions: "psd ai eps sketch fig blend",
    },
    CategoryPreset {
        id: "preset-ebooks",
        name: "电子书",
        extensions: "epub mobi azw azw3 pdf",
    },
    CategoryPreset {
        id: "preset-images",
        name: "磁盘映像",
        extensions: "iso img vhd vhdx",
    },
];
impl CategoryPreset {
    pub fn edit(&self) -> Edit {
        Edit::AddCategory {
            id: self.id.into(),
            name: self.name.into(),
            extensions: self.extensions.into(),
        }
    }
}
pub(super) use fm_settings::filter_sort_settings::EXTENSION_GROUPS;
