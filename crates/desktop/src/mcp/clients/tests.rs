use super::*;
use std::fs;
use tempfile::tempdir;
const EXE: &str = r"C:\Program Files\文書\FilesMate\filesmate-rust.exe";

fn client(path: &std::path::Path, client: Client) -> Target {
    Target {
        client,
        config: path.join("config"),
        skill: path.join("skills/filesmate/SKILL.md"),
    }
}

#[test]
fn all_formats_link_and_unlink_in_each_language() {
    for c in [
        Client::Codex,
        Client::Claude,
        Client::Cursor,
        Client::OpenCode,
        Client::Gemini,
        Client::Antigravity,
        Client::WorkBuddy,
        Client::Copilot,
        Client::Kivio,
        Client::DeepSeek,
    ] {
        for lang in Language::ALL {
            let dir = tempdir().unwrap();
            let t = client(dir.path(), c);
            assert_eq!(t.inspect(EXE), Status::Available);
            t.apply(EXE, Status::Available, true, lang).unwrap();
            let text = fs::read_to_string(&t.config).unwrap();
            assert!(text.contains("--mcp-link=") && !text.contains("--read-only"));
            let id=t.plan(EXE).unwrap().link.unwrap();
            assert_eq!(access::load(&id,EXE,true).unwrap().grant,Grant::default());
            assert!(
                fs::read_to_string(&t.skill)
                    .unwrap()
                    .starts_with("---\nname: filesmate\n")
            );
            let installed = fs::read_to_string(&t.skill).unwrap();
            assert!(installed.contains("include_cleanup") && installed.contains("snapshot_id"));
            assert!(installed.contains("dry_run") && installed.contains("workspace_status"));
            assert_eq!(installed.matches("```json").count(), 6);
            for api in ["continue_with","scan_id","scanning","release_snapshot","refine_search","files_truncated","next_cursor","use_index","content_contains"] {
                assert!(installed.contains(api),"{api}");
            }
            for block in installed.split("```json\n").skip(1) {
                let _: serde_json::Value =
                    serde_json::from_str(block.lines().next().unwrap()).unwrap();
            }
            fs::write(&t.skill, skill_397(lang)).unwrap();
            assert!(t.upgrade_skill(EXE).unwrap());
            assert_eq!(fs::read_to_string(&t.skill).unwrap(), installed);
            assert!(!t.upgrade_skill(EXE).unwrap());
            assert_eq!(t.inspect(EXE), Status::Linked);
            assert_eq!(
                t.apply(EXE, Status::Available, true, lang),
                Err(Problem::Changed)
            );
            assert_eq!(fs::read_to_string(&t.config).unwrap(), text);
            t.apply(EXE, Status::Linked, false, lang).unwrap();
            assert_eq!(t.inspect(EXE), Status::Available);
            assert!(!t.skill.exists());
            assert!(!fs::read_to_string(&t.config).unwrap().contains("filesmate"));
        }
    }
}

#[test]
fn preserve_jsonc_toml_and_foreign_servers() {
    let samples = [
        (
            Client::OpenCode,
            "\u{feff}// header\r\n{\"mcp\":{ /* keep , */ \"other\":{\"type\":\"local\",\"command\":[\"a\"],},},\"large\":10000000000000000001,}",
        ),
        (
            Client::Codex,
            "# keep\nmodel = 'm'\n[mcp_servers.other]\ncommand = 'a'\n# keep this too\n",
        ),
        (
            Client::WorkBuddy,
            r#"{"key":1.001200,"nested":{"mcpServers":{"x":3}},"mcpServers":{"other":{}}}"#,
        ),
    ];
    for (c, input) in samples {
        let Server::Absent(added) = config::plan(c, input, EXE).unwrap() else {
            panic!()
        };
        let Server::Owned(removed) = config::plan(c, &added, EXE).unwrap() else {
            panic!()
        };
        for content in [added, removed] {
            for marker in [
                "// header",
                "/* keep , */",
                "10000000000000000001",
                "# keep this too",
                "command = 'a'",
                "1.001200",
                "\"other\":{}",
            ] {
                if input.contains(marker) {
                    assert!(content.contains(marker), "{content:?}")
                }
            }
        }
    }
}

#[test]
fn invalid_or_custom_config_and_foreign_skills_are_preserved() {
    for (c, input) in [
        (Client::Codex, "[mcp_servers.filesmate]\ncommand='x'"),
        (
            Client::Claude,
            r#"{"mcpServers":{"filesmate":{"command":"x"}}}"#,
        ),
        (Client::Gemini, r#"{"mcpServers":[]}"#),
        (Client::WorkBuddy, r#"{"mcpServers":{},"mcpServers":{}}"#),
        (Client::OpenCode, "{"),
        (Client::Codex, "[broken"),
    ] {
        let dir = tempdir().unwrap();
        let t = client(dir.path(), c);
        fs::write(&t.config, input).unwrap();
        assert!(matches!(t.inspect(EXE), Status::Blocked(_)));
        assert!(t.apply(EXE, Status::Available, true, Language::En).is_err());
        assert_eq!(fs::read_to_string(&t.config).unwrap(), input);
        assert!(!t.skill.exists())
    }
    let dir = tempdir().unwrap();
    let t = client(dir.path(), Client::Cursor);
    fs::create_dir_all(t.skill.parent().unwrap()).unwrap();
    fs::write(&t.skill, "my skill").unwrap();
    assert_eq!(
        t.apply(EXE, Status::Available, true, Language::En),
        Err(Problem::Skill)
    );
    assert!(!t.config.exists());
    assert_eq!(fs::read_to_string(t.skill).unwrap(), "my skill")
}

#[test]
fn manual_readonly_registration_survives_disconnect() {
    let dir = tempdir().unwrap();
    let t = client(dir.path(), Client::Cursor);
    let before=serde_json::json!({"mcpServers":{"filesmate":{"command":EXE,"args":["--mcp","--read-only"]}}}).to_string();
    fs::write(&t.config, &before).unwrap();
    assert_eq!(t.inspect(EXE), Status::AddSkill);
    t.apply(EXE, Status::AddSkill, true, Language::Ja).unwrap();
    t.apply(EXE, Status::Manual, false, Language::ZhTw).unwrap();
    assert_eq!(fs::read_to_string(t.config).unwrap(), before)
}

#[test]
fn repair_changed_files_and_refuse_nonlocal_paths() {
    let dir = tempdir().unwrap();
    let t = client(dir.path(), Client::Gemini);
    t.apply(EXE, Status::Available, true, Language::En).unwrap();
    fs::remove_file(&t.skill).unwrap();
    assert_eq!(t.inspect(EXE), Status::Repair);
    t.apply(EXE, Status::Repair, true, Language::ZhCn).unwrap();
    assert_eq!(t.inspect(EXE), Status::Linked);
    assert_eq!(
        storage::swap(&t.skill, Some("changed"), None),
        Err(Problem::Changed)
    );
    assert!(t.skill.exists());
    assert!(!detect::local(std::path::Path::new(r"\\host\profile\file")));
    assert!(!detect::local(std::path::Path::new(r"C:\a\..\file")));
}

#[test]
fn kivio_preserves_server_list_settings_and_disabled_tools() {
    let before = r#"{"settings":{"chatTools":{"enabled":false,"servers":[{"id":"custom","command":"x"}]},"untouched":1.001200},"other":42}"#;
    let Server::Absent(new) = config::plan(Client::Kivio, before, EXE).unwrap() else {
        panic!()
    };
    let data: serde_json::Value = serde_json::from_str(&new).unwrap();
    let tools = &data["settings"]["chatTools"];
    assert_eq!(tools["enabled"], false);
    assert_eq!(tools["servers"][0]["command"], EXE);
    assert_eq!(tools["servers"][1]["id"], "custom");
    let Server::Owned(old) = config::plan(Client::Kivio, &new, EXE).unwrap() else {
        panic!()
    };
    assert_eq!(old, before);
    assert!(matches!(
        config::plan(Client::Kivio, &new.replace("--read-only", "--other"), EXE),
        Err(Problem::Conflict)
    ));
    for bad in [
        r#"{"settings":{"chatTools":{"servers":{}}}}"#,
        r#"{"settings":[]}"#,
        r#"{"settings":{},"settings":{}}"#,
    ] {
        assert!(config::plan(Client::Kivio, bad, EXE).is_err());
    }
}
#[test]
fn dsh_preserves_patch_bytes_and_rejects_foreign_entries() {
    let before = "\u{feff}# existing\r\n- insert:\r\n    - name: foo\r\n      config:\r\n        cwd: !!js process.cwd()\r\n";
    let Server::Absent(new) = config::plan(Client::DeepSeek, before, EXE).unwrap() else {
        panic!()
    };
    assert!(new.starts_with(before));
    let Server::Owned(restored) = config::plan(Client::DeepSeek, &new, EXE).unwrap() else {
        panic!()
    };
    assert_eq!(restored, before);
    assert!(matches!(
        config::plan(
            Client::DeepSeek,
            &new.replace("--read-only", "--custom"),
            EXE
        ),
        Err(Problem::Conflict)
    ));
    for bad in [
        "- insert:\n    - config: {serverName: FilesMate}\n",
        "- insert: [{id: filesmate-mcp}]",
        "not: a-sequence",
        "- [broken",
    ] {
        assert!(config::plan(Client::DeepSeek, bad, EXE).is_err());
    }
    assert!(matches!(
        config::plan(Client::DeepSeek, "[]\n", EXE),
        Ok(Server::Absent(_))
    ));
}

#[test]
fn upgrade_preserves_manual_missing_modified_and_disconnected_skills() {
    let temp = tempdir().unwrap();
    let t = client(temp.path(), Client::Codex);
    t.apply(EXE, Status::Available, true, Language::ZhCn)
        .unwrap();
    let cfg = fs::read_to_string(&t.config).unwrap();
    let old = skill_397(Language::ZhCn);
    let custom = format!("{old}\nMy own workflow.");
    fs::write(&t.skill, &custom).unwrap();
    assert!(!t.upgrade_skill(EXE).unwrap());
    assert_eq!(fs::read_to_string(&t.skill).unwrap(), custom);
    fs::remove_file(&t.skill).unwrap();
    assert!(!t.upgrade_skill(EXE).unwrap());
    assert!(!t.skill.exists());
    fs::write(&t.skill, &old).unwrap();
    assert!(t.upgrade_skill("Another.exe").is_err());
    for config in [
        String::new(),
        cfg.lines()
            .filter(|s| !s.contains("FILESMATE_MCP_CLIENT"))
            .collect::<Vec<_>>()
            .join("\n"),
    ] {
        fs::write(&t.config, &config).unwrap();
        assert!(!t.upgrade_skill(EXE).unwrap_or(false));
        assert_eq!(fs::read_to_string(&t.skill).unwrap(), old);
        assert_eq!(fs::read_to_string(&t.config).unwrap(), config);
    }
}

#[test]
fn managed_clients_are_independent_and_reconnecting_cannot_revive_grants() {
    let a=tempdir().unwrap(); let b=tempdir().unwrap();
    let codex=client(a.path(),Client::Codex);
    let cursor=client(b.path(),Client::Cursor);
    for t in [&codex,&cursor]{t.apply(EXE,Status::Available,true,Language::En).unwrap();}
    let first=codex.plan(EXE).unwrap().link.unwrap();
    let second=cursor.plan(EXE).unwrap().link.unwrap();
    assert_ne!(first,second);
    let grant=Grant{recycle:true,..Grant::default()};
    codex.change(EXE,Some(&first),&Grant::default(),&grant).unwrap();
    assert_eq!(access::load(&first,EXE,true).unwrap().grant,grant);
    assert_eq!(access::load(&second,EXE,true).unwrap().grant,Grant::default());
    assert!(access::load(&first,"foreign",true).is_err());
    assert_eq!(codex.change(EXE,Some(&first),&Grant::default(),&Grant::read_only()),Err(Problem::Changed));
    assert!(cursor.change(EXE,Some(&first),&grant,&Grant::read_only()).is_err());
    codex.apply(EXE,Status::Linked,false,Language::En).unwrap();
    assert!(access::load(&first,EXE,false).is_err());
    codex.apply(EXE,Status::Available,true,Language::En).unwrap();
    let fresh=codex.plan(EXE).unwrap().link.unwrap();
    assert_ne!(first,fresh);
    assert_eq!(access::load(&fresh,EXE,true).unwrap().grant,Grant::default());
    for t in [&codex,&cursor]{t.apply(EXE,Status::Linked,false,Language::En).unwrap();}
}

#[test]
fn legacy_links_require_explicit_migration_and_invalid_grants_fail_closed(){
    for c in [Client::Codex,Client::Cursor,Client::Kivio,Client::OpenCode,Client::DeepSeek]{
        let dir=tempdir().unwrap();let t=client(dir.path(),c);
        let Server::Absent(old)=config::plan(c,"",EXE).unwrap() else{panic!()};
        fs::write(&t.config,&old).unwrap();
        fs::create_dir_all(t.skill.parent().unwrap()).unwrap();
        fs::write(&t.skill,skill_397(Language::ZhTw)).unwrap();
        assert!(t.upgrade_skill(EXE).unwrap());
        assert_eq!(fs::read_to_string(&t.config).unwrap(),old);
        assert!(t.plan(EXE).unwrap().link.is_none());
        t.change(EXE,None,&Grant::read_only(),&Grant::default()).unwrap();
        let id=t.plan(EXE).unwrap().link.unwrap();
        for bad in [Grant{recycle:true,..Grant::read_only()},Grant{mode:Mode::Automatic,..Grant::default()}]{
            assert_eq!(t.change(EXE,Some(&id),&Grant::default(),&bad),Err(Problem::Invalid));
        }
        let value=access::load(&id,EXE,true).unwrap();
        assert_eq!(value.grant,Grant::default());
        fs::write(&t.config,old).unwrap();
        assert!(access::load(&id,EXE,true).is_err());
        access::revoke(&id).unwrap();
    }
}
