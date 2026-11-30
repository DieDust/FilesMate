//! Borrow the already bounded, inert binary sample; never read or decode again.
use fm_application::preview_model::markdown::{BlockKind,Document};

pub(crate) fn hex_text(document:Option<&Document>)->Option<&str> {
    document?.blocks.iter().find_map(|block|match &block.kind {
        BlockKind::Code{language,text,..} if language.as_ref()=="hex"=>Some(text.as_ref()),
        _=>None,
    })
}

/// GPUI shapes split('\n'), including a terminal empty line. The generated
/// hex has a final separator, but that separator is not another visible row.
/// Keep the complete original sample in the model and accessible label.
pub(crate) fn display_hex(hex: &str) -> &str {
    hex.trim_end_matches(['\r', '\n'])
}


/// Structured worker-provided byte counts, never parsed from localized prose.
pub(crate) fn sample_counts(text:&fm_contracts::UiText)->Option<(u64,u64)> {
    use fm_contracts::UiText;
    match text {
        UiText::Message{args,..}=>{
            let number=|name:&str|args.iter().find(|(key,_)|*key==name).and_then(|(_,value)|
                if let UiText::Verbatim(value)=value {value.parse::<u64>().ok()}else{None});
            let total=number("bytes")?;let sample=number("sample")?;
            (sample<=512&&sample<=total).then_some((total,sample))
        }
        UiText::Sequence(parts)=>parts.iter().find_map(sample_counts),
        UiText::Verbatim(_)=>None,
    }
}
pub(crate) fn sample_status(text:&fm_contracts::UiText)->fm_contracts::UiText {
    let Some((total,sample))=sample_counts(text)else{return fm_contracts::UiText::message("\u{91c7}\u{6837}\u{8303}\u{56f4}\u{672a}\u{786e}\u{8ba4}")};
    fm_contracts::UiText::format(if sample<total {
        "\u{5df2}\u{622a}\u{65ad} \u{b7} \u{663e}\u{793a} {sample} / {bytes} \u{5b57}\u{8282}"
    }else{"\u{5b8c}\u{6574}\u{6837}\u{672c} \u{b7} {sample} / {bytes} \u{5b57}\u{8282}"},
        &[("sample",sample.to_string()),("bytes",total.to_string())])
}
pub(crate) fn is_binary(document:Option<&Document>,text:&fm_contracts::UiText)->bool {
    sample_counts(text).is_some()&&hex_text(document).is_some()
}
#[cfg(test)]mod binary_reader_tests {
    use super::*;use fm_contracts::UiText;
    fn metadata(total:&str,sample:&str)->UiText {UiText::format("worker summary",&[("bytes",total.into()),("sample",sample.into())])}
    #[test]fn exactly512_is_complete_but_larger_file_is_explicitly_truncated(){
        assert_eq!(sample_counts(&metadata("512","512")),Some((512,512)));
        assert_eq!(sample_counts(&metadata("67108864","512")),Some((67108864,512)));
        let UiText::Message{key:complete,..}=sample_status(&metadata("512","512"))else{panic!()};
        let UiText::Message{key:truncated,..}=sample_status(&metadata("67108864","512"))else{panic!()};
        assert!(complete.starts_with("\u{5b8c}\u{6574}"));assert!(truncated.starts_with("\u{5df2}\u{622a}\u{65ad}"));
    }
    #[test]fn short_and_zero_metadata_do_not_invent_bytes(){assert_eq!(sample_counts(&metadata("7","7")),Some((7,7)));assert_eq!(sample_counts(&metadata("0","0")),Some((0,0)));}
    #[test]fn malformed_or_oversized_counts_never_claim_complete(){for(t,s)in[("512","513"),("7","8"),("x","7"),("7","-1"),("18446744073709551616","1")]{assert_eq!(sample_counts(&metadata(t,s)),None);}}
    #[test]fn localized_prose_is_not_metadata(){assert_eq!(sample_counts(&UiText::Verbatim("512 / 512 bytes".into())),None);}
    #[test]fn sequence_keeps_structured_worker_counts(){assert_eq!(sample_counts(&UiText::Sequence(vec![UiText::Verbatim("note".into()),metadata("4096","512")])),Some((4096,512)));}
    #[test]fn markdown_hex_fence_alone_is_not_binary(){let doc=fm_application::preview_model::markdown::parse("```hex\n00 FF\n```",false,||false).unwrap();assert!(hex_text(Some(&doc)).is_some());assert!(!is_binary(Some(&doc),&UiText::Verbatim("markdown source".into())));}
    #[test]fn bounded_hex_source_retains_all_offsets_and_bytes(){
        let mut hex=String::new();for row in 0..32 {use std::fmt::Write;write!(hex,"{:08X}  ",row*16).unwrap();for b in 0..16 {write!(hex,"{:02X} ",(row*16+b)%256).unwrap();}hex.push_str(" | ................\n");}
        let doc=fm_application::preview_model::markdown::parse(&format!("```hex\n{hex}```"),false,||false).unwrap();
        let actual=hex_text(Some(&doc)).unwrap();assert_eq!(display_hex(actual),hex.trim_end_matches('\n'));assert_eq!(actual.lines().count(),32);assert!(actual.lines().last().unwrap().starts_with("000001F0"));assert!(is_binary(Some(&doc),&metadata("4096","512")));
    }
}
