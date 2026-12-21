//! Preferred DropEffect carries preference. Mask known operation bits for forward compatibility.
//! No OS clipboard access: independently testable admission only.
pub(super) fn cut(bytes:Option<&[u8]>)->Result<bool,&'static str>{
    let Some(bytes)=bytes else{return Ok(false);};
    let raw: [u8;4]=bytes.get(..4).ok_or("剪贴板操作信息不完整，未执行粘贴，请重新复制或剪切。")?.try_into().unwrap();
    match u32::from_le_bytes(raw)&7{
        // Explorer may offer a shortcut alongside an ordinary copy. Paste
        // copies the data in that case and never infers a cut from a mask.
        1 | 5 => Ok(false),
        2 => Ok(true),
        _=>Err("剪贴板包含多种操作或不支持的链接；未粘贴。请重新选择复制或剪切后重试"),
    }
}
#[cfg(test)]mod tests {
 use super::*;
 #[test]fn absent_and_explicit_copy_are_copy(){assert_eq!(cut(None),Ok(false));assert_eq!(cut(Some(&1u32.to_le_bytes())),Ok(false));}
 #[test]fn only_explicit_move_is_move(){assert_eq!(cut(Some(&2u32.to_le_bytes())),Ok(true));for v in [0u32,3,4,6,7,u32::MAX]{assert!(cut(Some(&v.to_le_bytes())).is_err(),"{v}");}}
 #[test]fn copy_with_optional_link_never_cuts(){
    for flags in [5u32, 0x80000005] {assert_eq!(cut(Some(&flags.to_le_bytes())),Ok(false));}
 }
 #[test]fn short_data_is_not_silently_copy(){for n in 0..4{assert!(cut(Some(&[2,0,0,0][..n])).is_err());}}
 #[test]fn allocator_padding_does_not_change_intent(){assert_eq!(cut(Some(&[2,0,0,0,99,99,99,99])),Ok(true));}
}

#[cfg(test)]mod compatibility_tests {
 use super::*;
 #[test]fn unrelated_effect_bits_do_not_change_single_operation(){for flags in [0x80000000u32,0x100,0xfffffff8]{assert_eq!(cut(Some(&(flags|1).to_le_bytes())),Ok(false));assert_eq!(cut(Some(&(flags|2).to_le_bytes())),Ok(true));}}
}
