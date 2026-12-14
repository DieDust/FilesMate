//! Human-readable logical size; no filesystem reads and no inference for incomplete walks.
pub(super) fn plain_size(bytes:u64,directories:usize,links:usize)->String{
 let size=if bytes<1024{format!("{bytes} B")}else{fm_settings::localization::format("{}（{bytes} 字节）", &[("0", (crate::columns::format_size(bytes)).to_string()), ("bytes", bytes.to_string())])};
 match (directories,links){
  (0,0)=>size,(d,0)=>fm_settings::localization::format("{size} · {d} 个目录未计入", &[("size", size.to_string()), ("d", d.to_string())]),(0,l)=>fm_settings::localization::format("{size} · {l} 个链接未计入", &[("size", size.to_string()), ("l", l.to_string())]),
  (d,l)=>fm_settings::localization::format("{size} · {d} 个目录、{l} 个链接未计入", &[("size", size.to_string()), ("d", d.to_string()), ("l", l.to_string())]),
 }
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn clean_small_file(){assert_eq!(plain_size(82,0,0),"82 B");assert_eq!(plain_size(0,0,0),"0 B");}
 #[test]fn larger_file_keeps_exact_count(){assert!(plain_size(1536,0,0).contains("1536 字节"));}
 #[test]fn exclusions_are_not_lost(){assert!(plain_size(2,0,1).contains("1 个链接"));assert!(plain_size(2,1,0).contains("1 个目录"));assert!(plain_size(2,1,2).contains("2 个链接"));}
}
