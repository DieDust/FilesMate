//! Settings/menu model. Persistence uses the existing Preferences/Store writer.
use fm_contracts::{CustomFileExtension, FileCommand, NewFileFormat};
use serde::{Deserialize, Serialize};

const MAX_CUSTOM_TYPES: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewFileType {
    pub format: NewFileFormat,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewFileCatalog {
    entries: Vec<NewFileType>,
}

impl Default for NewFileCatalog {
    fn default() -> Self {
        Self {
            entries: NewFileFormat::ALL
                .into_iter()
                .map(|format| NewFileType {
                    format,
                    enabled: true,
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum NewFileSettingsAction {
    Add(NewFileFormat),
    Remove(NewFileFormat),
    SetEnabled(NewFileFormat, bool),
}

impl NewFileCatalog {
    pub fn entries(&self) -> &[NewFileType] {
        &self.entries
    }

    pub fn enabled(&self) -> impl Iterator<Item = NewFileFormat> + '_ {
        self.entries
            .iter()
            .filter(|entry| entry.enabled)
            .map(|entry| entry.format.clone())
    }

    pub fn available_to_add(&self) -> impl Iterator<Item = NewFileFormat> + '_ {
        NewFileFormat::ALL
            .into_iter()
            .filter(|format| !self.entries.iter().any(|entry| entry.format == *format))
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.custom_count() > MAX_CUSTOM_TYPES {
            return Err(custom_limit());
        }
        for (index, entry) in self.entries.iter().enumerate() {
            if self.entries[..index]
                .iter()
                .any(|other| other.format == entry.format)
            {
                return Err(crate::localization::tr("新建格式目录不能包含重复类型").into());
            }
            if shadows_builtin_extension(&entry.format) {
                return Err(crate::localization::tr("此扩展名已在新建类型中").into());
            }
        }
        Ok(())
    }

    /// Apply to the settings draft; the host commits through its normal save flow.
    pub fn apply(&mut self, action: NewFileSettingsAction) -> Result<(), String> {
        self.validate()?;
        match action {
            NewFileSettingsAction::Add(format) => {
                let custom = matches!(format, NewFileFormat::Custom(_));
                if self.entries.iter().any(|entry| entry.format == format) || shadows_builtin_extension(&format) {
                    return Err(crate::localization::tr(if custom {
                        "此扩展名已在新建类型中"
                    } else {
                        "该新建类型已在目录中"
                    }).into());
                }
                if custom && self.custom_count() >= MAX_CUSTOM_TYPES {
                    return Err(custom_limit());
                }
                self.entries.push(NewFileType {
                    format,
                    enabled: true,
                });
            }
            NewFileSettingsAction::Remove(format) => {
                let index = self.index(&format)?;
                self.entries.remove(index);
            }
            NewFileSettingsAction::SetEnabled(format, enabled) => {
                let index = self.index(&format)?;
                self.entries[index].enabled = enabled;
            }
        }
        Ok(())
    }

    pub fn add_custom(&mut self, input: &str) -> Result<(), String> {
        let extension = CustomFileExtension::parse(input).ok_or_else(||
            crate::localization::tr("扩展名请使用 1–32 个英文字母、数字、短横线或下划线"))?;
        self.apply(NewFileSettingsAction::Add(NewFileFormat::Custom(extension)))
    }

    fn custom_count(&self) -> usize {
        self.entries.iter().filter(|entry| matches!(entry.format, NewFileFormat::Custom(_))).count()
    }

    fn index(&self, format: &NewFileFormat) -> Result<usize, String> {
        self.entries
            .iter()
            .position(|entry| &entry.format == format)
            .ok_or_else(|| crate::localization::tr("该新建类型不在目录中").into())
    }

    /// Pure adapter: capture the target with Runtime::capture, then submit this
    /// command through the existing OperationHub. Never create files from a menu.
    pub fn command(&self, format: NewFileFormat, name: String) -> Result<FileCommand, String> {
        self.validate()?;
        if !self.enabled().any(|entry| entry == format) {
            return Err(crate::localization::tr("该新建类型已禁用或移除").into());
        }
        if !format.matches_extension(&name) {
            return Err(crate::localization::format("文件名必须使用 .{} 扩展名", &[("0", format!("{}", format.extension().unwrap()))]));
        }
        Ok(FileCommand::CreateFromTemplate { name, format })
    }
}

fn shadows_builtin_extension(format: &NewFileFormat) -> bool {
    let NewFileFormat::Custom(extension) = format else { return false; };
    NewFileFormat::ALL.iter().any(|other| other.extension() == Some(extension.as_str()))
}

fn custom_limit() -> String {
    crate::localization::format("最多可添加 {count} 种自定义类型", &[("count", MAX_CUSTOM_TYPES.to_string())])
}
