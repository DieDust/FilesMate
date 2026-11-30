//! Fixed ZIP status; central counts and physical file bytes have distinct meanings.
use super::*;
impl PreviewWindow{
 pub(super)fn archive_status(&self)->Option<(String,String)>{
  if self.mode!=PaneMode::Preview||!self.available||self.aggregate||self.loading{return None;}
  if !self.file.path.extension().and_then(|e|e.to_str()).is_some_and(|e|e.eq_ignore_ascii_case("zip")){return None;}
  let (mut status,bytes,metadata_only)=if let Some(catalog)=self.catalog.as_ref().filter(|c|c.archive){
   let mut status=fm_settings::localization::format(if catalog.truncated{"preview.catalog.archive_partial"}else{"preview.catalog.total"},&[("shown",catalog.entries.len().to_string()),("total",catalog.total.to_string())]);
   if catalog.issues>0{status.push_str(" · ");status.push_str(&fm_settings::localization::format("preview.catalog.issues",&[("count",catalog.issues.to_string())]));}
   if let Some(issue)=catalog.diagnostics.first(){status.push_str("\n");status.push_str(issue);}
   (status,catalog.source_bytes,false)
  }else{
   if !self.failed_preview(){return None;}
   let bytes=self.information.as_ref().filter(|i|i.file==self.file&&!i.is_dir&&!matches!(i.verification,EntryVerification::Failed(_))).and_then(|i|i.size);
   ("条目未读取".to_owned(),bytes,true)
  };
  status.push_str(" · ");
  match bytes{Some(bytes)=>status.push_str(&format!("压缩包 {}",crate::columns::format_size(bytes))),None=>status.push_str("压缩包大小未知")};
  let accessible=match bytes{Some(bytes)=>format!("{status} · 压缩包原始字节 {bytes} B{}",if metadata_only{" · 来源：已捕获文件元数据"}else{""}),None=>status.clone()};
  Some((status,accessible))
 }
}
