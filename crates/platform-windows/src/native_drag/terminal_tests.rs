use super::*;
use fm_contracts::{FileId,LocatedFile};

fn outcome(states:&[&str])->Outcome {
    Outcome {returned:0x40100,effect:1,performed:Some(1),logical:None,paste_succeeded:None,
        completion:Completion::Ended {result:0,effect:1},feedback_conflict:false,
        source_cleanup_rejected:false,sources:states.iter().enumerate().map(|(index,state)|
            (LocatedFile {id:FileId {volume:1,object:index as u64},
                path:format!("C:/mock-no-io/{index}").into()},(*state).into())).collect()}
}

#[test]
fn v66_terminal_target_failure_is_visible_alongside_cleanup_refusal() {
    for (result,status,word) in [(-2147467259,TransferStatus::TargetFailed,"失败"),
        (-2147467260,TransferStatus::TargetCancelled,"取消")] {
        let mut value=outcome(&["Unchanged","Unchanged"]);
        value.source_cleanup_rejected=true;
        value.completion=Completion::Ended {result,effect:2};
        let assessment=value.assessment();
        assert_eq!(assessment.status,status);assert_eq!(assessment.confirmed_effect,None);
        let message=assessment.message().unwrap();
        assert!(message.contains(word));assert!(message.contains("暂不支持"));
        assert!(message.contains("来源已保留"));assert!(message.contains("可能已有副本"));
        value.sources[1].1="Missing".into();
        let message=value.assessment().message().unwrap();
        assert!(!message.contains("来源已保留"));assert!(message.contains("来源已有变化"));
    }
}

#[test]
fn v66_terminal_positive_hresult_never_becomes_failure_or_success() {
    let mut value=outcome(&["Unchanged"]);
    value.completion=Completion::Ended {result:1,effect:1};
    let assessment=value.assessment();
    assert_eq!(assessment.status,TransferStatus::NonFinalSuccessCode);
    assert_eq!(assessment.confirmed_effect,None);
    assert!(!assessment.message().unwrap().contains("失败"));
    assert!(assessment.message().unwrap().contains("核验"));
}

#[test]
fn v66_terminal_cancel_is_clean_only_without_target_receipts_and_with_sources() {
    let mut value=outcome(&["Unchanged"]);
    value.returned=0x40101;value.completion=Completion::Synchronous;value.performed=None;
    assert_eq!(value.assessment().status,TransferStatus::CancelledUnchanged);
    for receipt in [0,1,2,4] {
        value.performed=Some(receipt);
        assert_ne!(value.assessment().status,TransferStatus::CancelledUnchanged);
        assert_eq!(value.assessment().confirmed_effect,None);
    }
    value.performed=None;value.sources.clear();
    assert_ne!(value.assessment().status,TransferStatus::CancelledUnchanged);
}

#[test]
fn dropping_without_an_effect_or_source_changes_is_unchanged() {
    let mut value = outcome(&["Unchanged"]);
    value.effect = 0;
    value.completion = Completion::Synchronous;
    value.performed = None;
    assert_eq!(value.assessment().status, TransferStatus::CancelledUnchanged);

    value.sources[0].1 = "Missing".into();
    assert_ne!(value.assessment().status, TransferStatus::CancelledUnchanged);
}

#[test]
fn agreeing_copy_receipts_confirm_only_copy_without_source_cleanup() {
    let mut value = outcome(&["Unchanged"]);
    value.completion = Completion::CopyEffectsVerified;
    value.logical = Some(1);
    let verified = value.assessment();
    assert_eq!(verified.status, TransferStatus::ConfirmedCopy);
    assert_eq!(verified.confirmed_effect, Some(1));
    assert!(!verified.target_end_received && !verified.source_cleanup_supported);

    value.logical = None;
    assert_eq!(value.confirmed_effect(), None);
    value.logical = Some(1);
    value.sources[0].1 = "Missing".into();
    assert_eq!(value.confirmed_effect(), None);
}

#[test]
fn v66_terminal_copy_and_target_owned_move_preserve_existing_evidence_rules() {
    assert_eq!(outcome(&["Unchanged"]).assessment().confirmed_effect,Some(1));
    let mut value=outcome(&["Missing","Missing"]);
    value.performed=Some(0);value.completion=Completion::Ended {result:0,effect:0};
    assert_eq!(value.assessment().status,TransferStatus::ConfirmedTargetMove);
    assert_eq!(value.assessment().confirmed_effect,Some(2));
    value.sources[1].1="Unchanged".into();
    assert_eq!(value.assessment().status,TransferStatus::MoveIncomplete);
    assert_eq!(value.assessment().sources.missing,1);
    assert!(value.assessment().message().unwrap().contains("部分"));
}

#[test]
fn v66_terminal_cleanup_refusal_is_never_relabelled_as_confirmed_copy() {
    for states in [&["Unchanged","Unchanged"][..],&["Missing","Missing"][..]] {
        let mut value=outcome(states);value.source_cleanup_rejected=true;
        assert_eq!(value.assessment().status,TransferStatus::SourceCleanupUnsupported);
        assert_eq!(value.assessment().confirmed_effect,None);
        assert!(!value.assessment().source_cleanup_supported);
    }
}

#[test]
fn v66_terminal_local_wait_end_never_claims_foreign_completion() {
    for (completion,status) in [(Completion::TimedOut,TransferStatus::CompletionTimedOut),
        (Completion::WaitingCancelled,TransferStatus::WaitStopped),
        (Completion::ProtocolError,TransferStatus::InvalidFeedback)] {
        let mut value=outcome(&["Missing"]);value.completion=completion;
        let assessment=value.assessment();
        assert_eq!(assessment.status,status);assert_eq!(assessment.confirmed_effect,None);
        assert!(!assessment.target_end_received);
    }
}

#[test]
fn v66_terminal_source_audit_counts_mixed_and_unreadable_items() {
    let value=outcome(&["Unchanged","Missing","Replaced","Unreadable: denied","unrecognized"]);
    let assessment=value.assessment();
    assert_eq!(assessment.sources,SourceCounts {total:5,same_identity:1,missing:1,replaced:1,unreadable:2});
    assert_eq!(assessment.status,TransferStatus::SourcesUnverified);
    assert_eq!(assessment.confirmed_effect,None);
}

#[test]
fn v66_terminal_matrix_never_promotes_failure_conflict_or_refusal() {
    for completion in [Completion::Synchronous,Completion::Ended {result:0,effect:1},
        Completion::Ended {result:-1,effect:1},Completion::TimedOut,Completion::WaitingCancelled,Completion::ProtocolError] {
      for returned in [0x40100,0x40101,-1] {
       for refusal in [false,true] {
        for conflict in [false,true] {
         for states in [&["Unchanged"][..],&["Missing"][..],&["Replaced"][..],&[][..]] {
            let mut value=outcome(states);value.completion=completion;value.returned=returned;
            value.source_cleanup_rejected=refusal;value.feedback_conflict=conflict;
            let assessment=value.assessment();
            if assessment.confirmed_effect.is_some() {
                assert_eq!(returned,0x40100);assert!(!refusal);assert!(!conflict);
                assert!(!states.is_empty());
                assert!(matches!(completion,Completion::Synchronous|Completion::Ended {result:0,..}));
                assert_eq!(assessment.confirmed_effect,value.confirmed_effect());
            }
         }
        }
       }
      }
    }
}
