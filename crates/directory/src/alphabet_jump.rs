//! Alphabet navigation uses the same initial as the directory name comparator.
pub const GROUPS: usize = 27;
const OTHER: u8 = 26;
pub fn group(name: &str) -> u8 {
    let mut chars = name.chars();
    let Some(ch) = chars.next() else { return OTHER };
    let (first, _) = crate::pinyin::spelling(ch, chars.as_str());
    if first.is_ascii_alphabetic() { first.to_ascii_lowercase() as u8 - b'a' } else { OTHER }
}
pub fn label(group:u8)->String{
    match group {0..=25=>char::from(b'A'+group).to_string(),_=>"#".into()}
}
/// The first visual position in each section of one ordered projection.
pub type Positions = [Option<usize>; GROUPS];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    All,
    Folders,
    Files,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Sections {
    folders: Positions,
    files: Positions,
}
impl Sections {
    pub fn add(&mut self, name: &str, position: usize, directory: bool) {
        self.add_group(group(name), position, directory);
    }

    pub fn add_group(&mut self, group: u8, position: usize, directory: bool) {
        let matching = if directory { &mut self.folders } else { &mut self.files };
        matching[usize::from(group)].get_or_insert(position);
    }

    pub fn positions(self, scope: Scope) -> Positions {
        match scope {
            Scope::Folders => self.folders,
            Scope::Files => self.files,
            Scope::All => std::array::from_fn(|i| match (self.folders[i], self.files[i]) {
                (Some(folder), Some(file)) => Some(folder.min(file)),
                (folder, file) => folder.or(file),
            }),
        }
    }
}

#[derive(Debug)]
pub(crate) struct AlphabetPrefix {
    pub(crate) after: i64,
    first: Sections,
    pub(crate) eof: bool,
}
impl Default for AlphabetPrefix {
    fn default() -> Self { Self { after: -1, first: Sections::default(), eof: false } }
}
impl AlphabetPrefix {
    pub(crate) fn record(&mut self, name: &str, position: usize, directory: bool) {
        self.first.add(name, position, directory);
    }
    pub(crate) fn positions(&self) -> Option<Sections> {
        self.eof.then_some(self.first)
    }
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn default_mandarin_readings_share_ascii_groups(){
        for (name,want) in [("Alpha",0),("zulu",25),("7.zip",26),("0.txt",26),("０",26),("５.txt",26),("8.txt",26),("Ａ",0),("中文",25),("历史",11),
            ("檔案",3),("行程",23),("重庆",2),("重阳",2),("重量",25),("長沙",2),("厦门",23),("𠀀.txt",7),(".git",26),("éclair",26),("🗃️",26),("",26)]{
            assert_eq!(group(name),want,"{name}");
        }
        assert_eq!(GROUPS,27);assert_eq!(label(OTHER),"#");
        assert!((0..GROUPS as u8).all(|n|label(n)!="中"));
    }
}
