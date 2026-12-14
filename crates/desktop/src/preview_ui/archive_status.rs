//! Archive status separates member counts from the physical archive size.
use super::*;
impl PreviewWindow{
 pub(super)fn archive_status(&self)->Option<(String,String)>{
  if self.mode!=PaneMode::Preview||!self.available||self.aggregate||self.loading{return None;}
  if !fm_preview::is_archive(&self.file.path){return None;}
  let (mut status,bytes,metadata_only)=if let Some(catalog)=self.catalog.as_ref().filter(|c|c.archive){
   let mut status=fm_settings::localization::format(if catalog.truncated{"preview.catalog.archive_partial"}else{"preview.catalog.total"},&[("shown",catalog.entries.len().to_string()),("total",catalog.total.to_string())]);
   if catalog.issues>0{status.push_str(" · ");status.push_str(&fm_settings::localization::format("preview.catalog.issues",&[("count",catalog.issues.to_string())]));}
   if let Some(issue)=catalog.diagnostics.first(){status.push_str("\n");status.push_str(issue);}
   (status,catalog.source_bytes,false)
  }else{
   if !self.failed_preview(){return None;}
   let bytes=self.information.as_ref().filter(|i|i.file==self.file&&!i.is_dir&&!matches!(i.verification,EntryVerification::Failed(_))).and_then(|i|i.size);
   (fm_settings::localization::tr("条目未读取").to_owned(),bytes,true)
  };
  if let Some(bytes) = bytes {
   status.push_str(" · ");
   status.push_str(&crate::columns::format_size(bytes));
  }
  let accessible=match bytes{Some(bytes)=>format!("{status} · {bytes} B{}",if metadata_only{fm_settings::localization::tr(" · 元数据")}else{""}),None=>status.clone()};
  Some((status,accessible))
 }
}
