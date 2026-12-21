use super::*;
use folder_repair::{Failure, inspect};

const EXE: &str = r"C:\Apps\文件管理\filesmate-rust.exe";

fn installed(verb: &'static str, receipt: bool) -> Fixture {
    let mut b = Fixture {
        missing_portable: Some(EXE.into()),
        ..Default::default()
    };
    let p = Plan::with_verb(EXE, Toggle::DefaultFolders, LaunchMode::Installed, verb).unwrap();
    p.set(&mut b, true).unwrap();
    if !receipt {
        b.values.remove(&(JOURNAL.into(), "DefaultFolders".into()));
    }
    b
}

fn run(b: &mut Fixture) -> Result<(), Failure> {
    let plan = inspect(b).unwrap().unwrap();
    let root = std::env::temp_dir();
    match plan.test_commit(b, &root) {
        Ok(path) => {
            std::fs::remove_file(path).unwrap();
            Ok(())
        }
        Err(Failure::Write(path)) => {
            std::fs::remove_file(&path).unwrap();
            Err(Failure::Write(path))
        }
        Err(e) => Err(e),
    }
}

#[test]
fn intact_journal_and_stripped_journal_keep_other_handlers() {
    for receipt in [true, false] {
        for verb in [DEFAULT_VERB, SECONDARY_VERB] {
            let mut b = installed(verb, receipt);
            let mut others = BTreeMap::new();
            for (key, name) in [
                (DIRECTORY, ""),
                (DIRECTORY_OPEN_COMMAND, ""),
                (RECYCLE_BIN, ""),
                (RUN, "FilesMate"),
            ] {
                others.insert(
                    (key.to_owned(), name.to_owned()),
                    Raw::sz("Custom file manager"),
                );
            }
            b.values.extend(others.clone());
            run(&mut b).unwrap();
            assert_eq!(b.values, others);
            assert!(inspect(&mut b).unwrap().is_none());
        }
    }
}

#[test]
fn selectors_or_literal_command_can_survive_on_their_own() {
    for key in [DIRECTORY, FOLDER, DIRECTORY_OPEN_COMMAND] {
        let mut b = installed(DEFAULT_VERB, false);
        b.values.retain(|(k, _), _| k == key);
        run(&mut b).unwrap();
        assert!(b.values.is_empty());
    }
}

#[test]
fn preserve_foreign_command_and_refuse_unverified_owners() {
    for command in [
        format!(r#""{EXE}" --portable --open "%1""#),
        format!(r#""{EXE}" --installed --open "%1" --extra"#),
        String::from(r#""C:\another.exe" --installed --open "%1""#),
        String::from(r#""\\nas\share\filesmate-rust.exe" --installed --open "%1""#),
    ] {
        let mut b = installed(DEFAULT_VERB, false);
        b.values.clear();
        b.values.insert(
            (DIRECTORY_OPEN_COMMAND.into(), String::new()),
            Raw::sz(&command),
        );
        let writes = b.writes;
        assert!(inspect(&mut b).unwrap().is_none());
        assert_eq!(writes, b.writes);
    }
    let mut b = installed(DEFAULT_VERB, true);
    b.values.insert(
        (JOURNAL.into(), "DefaultFolders".into()),
        Raw::sz("damaged"),
    );
    let before = b.values.clone();
    assert!(inspect(&mut b).is_err());
    assert_eq!(before, b.values);
}

#[test]
fn changed_selection_or_extended_contract_invalidates_approval() {
    for receipt in [true, false] {
        let mut b = installed(DEFAULT_VERB, receipt);
        let approved = inspect(&mut b).unwrap().unwrap();
        b.values
            .insert((DIRECTORY.into(), String::new()), Raw::sz("other"));
        let before = b.values.clone();
        assert!(matches!(
            approved.test_commit(&mut b, &std::env::temp_dir()),
            Err(Failure::Review)
        ));
        assert_eq!(b.values, before);
        b.values.insert(
            (
                format!(r"{DIRECTORY}\{DEFAULT_VERB}"),
                "DelegateExecute".into(),
            ),
            Raw::sz("other"),
        );
        assert!(inspect(&mut b).is_err());
    }
}

#[test]
fn write_failures_rollback_in_both_modes() {
    for receipt in [true, false] {
        for after in [false, true] {
            for step in 1..=(9 + usize::from(receipt)) {
                let mut b = installed(DEFAULT_VERB, receipt);
                let before = b.values.clone();
                b.fail = Some((b.writes + step, after));
                assert!(matches!(run(&mut b), Err(Failure::Write(_))));
                assert_eq!(before, b.values);
            }
        }
    }
}
