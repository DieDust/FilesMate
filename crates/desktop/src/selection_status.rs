//! Pure footer presentation: no IO or implicit measurement.
#[derive(Default)]
pub struct Totals {pub bytes:u64,pub known:usize,pub unknown_files:usize,pub unknown_folders:usize,pub pending:usize,pub overflow:bool}
impl Totals {
    pub fn add(&mut self,bytes:u64){if let Some(total)=self.bytes.checked_add(bytes){self.bytes=total;}else{self.overflow=true;}}
    /// Pending and unknown folders are disjoint. A previous measurement
    /// must not be shown as the new value during a fresh measurement.
    pub fn folder(&mut self, measuring: bool, measured: Option<(u64, bool)>) {
        if measuring {
            self.pending += 1;
            self.unknown_folders = self.unknown_folders.saturating_sub(1);
        } else if let Some((bytes, complete)) = measured {
            self.add(bytes);
            self.known += 1;
            if complete {
                self.unknown_folders = self.unknown_folders.saturating_sub(1);
            }
        }
    }
    pub fn label(&self,format:impl Fn(u64)->String)->String {
        let incomplete=self.unknown_files+self.unknown_folders+self.pending>0;
        let mut parts=Vec::new();
        if self.overflow {parts.push(fm_settings::localization::tr("选中大小超出显示范围").into());}
        else if self.known>0 {parts.push(format!("{} {}",if incomplete {fm_settings::localization::tr("已知大小")}else{fm_settings::localization::tr("选中大小")},format(self.bytes)));}
        if self.unknown_files>0 {parts.push(fm_settings::localization::format("{} 项大小待核实", &[("0", format!("{}", self.unknown_files))]));}
        if self.unknown_folders>0 {parts.push(fm_settings::localization::format("{} 个文件夹未完整统计", &[("0", format!("{}", self.unknown_folders))]));}
        if self.pending>0 {parts.push(fm_settings::localization::format("{} 个文件夹统计中…", &[("0", format!("{}", self.pending))]));}
        parts.join(" · ")
    }
}
#[cfg(test)] mod tests {
 use super::*;fn bytes(n:u64)->String{format!("{n} B")}
 #[test] fn selected_empty_file_is_real_zero(){assert_eq!(Totals{known:1,..Default::default()}.label(bytes),"选中大小 0 B");}
 #[test] fn unmeasured_folder_never_claims_zero(){let text=Totals{unknown_folders:1,..Default::default()}.label(bytes);assert!(!text.contains("0 B"));assert!(text.contains("未完整统计"));}
 #[test] fn mixed_and_pending_totals_are_explicit(){let text=Totals{bytes:37,known:1,unknown_files:2,unknown_folders:1,pending:1,..Default::default()}.label(bytes);assert!(text.starts_with("已知大小 37 B"));assert!(text.contains("2 项大小待核实"));assert!(text.contains("统计中"));}
 #[test] fn pending_folder_is_not_also_reported_as_unknown_or_as_an_old_total() {
    let mut t = Totals { unknown_folders: 3, ..Default::default() };
    t.folder(true, Some((777, true)));
    t.folder(false, Some((3, true)));
    t.folder(false, Some((5, false)));
    assert_eq!((t.unknown_folders, t.pending, t.known, t.bytes), (1, 1, 2, 8));
    let mut t = Totals { unknown_folders: 1, ..Default::default() };
    t.folder(true, None);
    assert_eq!(t.label(bytes), "1 个文件夹统计中…");
 }
 #[test] fn overflow_cannot_wrap(){let mut total=Totals{bytes:u64::MAX,known:2,..Default::default()};total.add(1);assert!(total.overflow);assert_eq!(total.label(bytes),"选中大小超出显示范围");}
}


/// Recompute display totals only when the complete authoritative selection is cached.
/// This does not grant a handle proof, Capture, or file-operation authority.
pub(crate) struct Observation {pub selected:bool,pub fresh:bool,pub folder:bool,pub known_bytes:Option<u64>}
pub(crate) fn cached_totals(selected:usize,rows:impl Iterator<Item=Observation>)->Option<Totals>{
    if selected==0{return None}
    let mut count=0;let mut total=Totals::default();
    for row in rows.filter(|r|r.selected){
        if !row.fresh{return None}count+=1;
        if row.folder{total.unknown_folders+=1}
        else if let Some(bytes)=row.known_bytes{total.add(bytes);total.known+=1}
        else{total.unknown_files+=1}
    }
    (count==selected).then_some(total)
}
#[cfg(test)]mod cached_display_tests {
 use super::*;
 fn row(bytes:Option<u64>)->Observation{Observation{selected:true,fresh:true,folder:false,known_bytes:bytes}}
 #[test]fn retained_known_12k_is_displayed_and_real_zero_is_distinct_from_unknown(){
  let t=cached_totals(1,[row(Some(12288))].into_iter()).unwrap();assert_eq!((t.bytes,t.known,t.unknown_files),(12288,1,0));
  assert_eq!(cached_totals(1,[row(Some(0))].into_iter()).unwrap().known,1);
  assert_eq!(cached_totals(1,[row(None)].into_iter()).unwrap().unknown_files,1);
 }
 #[test]fn stale_or_partial_selection_cannot_override_actor_totals(){
  assert!(cached_totals(2,[row(Some(12))].into_iter()).is_none());let mut r=row(Some(12));r.fresh=false;assert!(cached_totals(1,[r].into_iter()).is_none());
 }
 #[test]fn folders_and_overflow_keep_honest_boundaries(){
  let mut r=row(None);r.folder=true;assert_eq!(cached_totals(1,[r].into_iter()).unwrap().unknown_folders,1);
  let t=cached_totals(2,[row(Some(u64::MAX)),row(Some(1))].into_iter()).unwrap();assert!(t.overflow);
 }
}
