//! Format a user-requested snapshot from the finished, visible report.
//! Avoid rebuilding text during scrolling or requesting any new OS handles.
use super::*;
use std::time::{Duration, Instant};

impl State {
    pub(super) fn report_text(&self, generation: u64) -> Option<String> {
        if !self.ready(generation) || self.confirm_end.is_some() {
            return None;
        }
        let report = self.report.as_ref()?;
        let tr = fm_settings::localization::tr;
        let mut lines = vec![format!("FilesMate · {}", tr("谁在占用"))];
        for item in &self.files {
            lines.push(format!("{}  {}", tr("目标"), item.path.display()));
        }
        if self.files.is_empty()
            && let Some(root) = &self.drive
        {
            lines.push(format!("{}  {}", tr("目标"), root.display()));
        }
        let partial = report.partial || report.coverage.references_limited;
        if partial {
            lines.push(tr("部分结果").into());
        }
        lines.push(view::report_details(report));
        if report.owners.is_empty() {
            lines.push(
                tr(if partial {
                    "可检查范围内未发现占用进程"
                } else {
                    "当前检查范围内未发现占用进程"
                })
                .into(),
            );
        }
        for (owner, resources) in report.owners.iter().zip(&self.resources) {
            lines.push(String::new());
            let mut title = format!("{} · PID {}", owner.name(), owner.pid);
            if !owner.can_end {
                title.push_str(" · ");
                title.push_str(tr("lock.owner.protected"));
            }
            lines.push(title);
            if Path::new(&owner.image).is_absolute() {
                lines.push(format!(
                    "  {}  {}",
                    tr("lock.owner.executable"),
                    owner.image
                ));
            }
            for &resource in resources {
                let path = resource.path(owner);
                if path.as_ref() != owner.image {
                    lines.push(format!("  {}  {}", resource.label(owner, &path), path));
                }
            }
        }
        Some(lines.join("\r\n"))
    }

    pub(super) fn copied(&self, id: u64) -> bool {
        self.copied_item.is_some_and(|(item, _)| item == id)
    }
}

impl Browser {
    pub(super) fn copy_owner_text(
        &mut self,
        generation: u64,
        id: u64,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self
            .lock_owners
            .as_mut()
            .filter(|s| s.generation == generation)
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let stamp = (id, Instant::now());
        state.copied_item = Some(stamp);
        cx.notify();
        cx.spawn(async move |host, cx| {
            gpui::Timer::after(Duration::from_millis(1500)).await;
            let _ = host.update(cx, |host, cx| {
                if let Some(state) = &mut host.lock_owners
                    && state.generation == generation
                    && state.copied_item == Some(stamp)
                {
                    state.copied_item = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use native::{Owner, Report};

    fn owner(pid: u32, created: u64, can_end: bool) -> Owner {
        Owner {
            pid,
            created,
            can_end,
            image: format!(r"C:\app\editor{pid}.exe"),
            image_file: None,
            files: Vec::new(),
            references: vec![r"C:\資料\测试.txt".into()],
            modules: vec![r"C:\app\module.dll".into()],
        }
    }

    fn loaded() -> State {
        let mut state = State::new(
            vec![LocatedFile {
                path: r"C:\資料".into(),
                id: fm_contracts::FileId {
                    volume: 123,
                    object: 456,
                },
            }],
            None,
        );
        state.generation = 11;
        state.set_report(Report {
            owners: vec![
                owner(301, 1, true),
                owner(302, 2, true),
                owner(303, 3, false),
            ],
            partial: true,
            scanned: 2,
            ..Default::default()
        });
        state
    }

    #[test]
    fn never_copy_a_stale_cancelled_or_in_flight_owner_report() {
        let mut s = loaded();
        let text = s.report_text(11).unwrap();
        for term in [
            r"C:\資料",
            r"C:\資料\测试.txt",
            "PID 301",
            "PID 302",
            "PID 303",
            r"C:\app\editor303.exe",
            r"C:\app\module.dll",
            fm_settings::localization::tr("部分结果"),
        ] {
            assert!(text.contains(term), "{term}");
        }
        assert!(text.contains("\r\n"));
        assert!(s.report_text(12).is_none());
        s.busy = true;
        assert!(s.report_text(11).is_none());
        s.busy = false;
        s.acting = true;
        assert!(s.report_text(11).is_none());
        s.acting = false;
        s.confirm_end = Some(EndRequest {
            token: 5,
            owners: s.chosen.clone(),
        });
        assert!(s.report_text(11).is_none());
        s.set_report(Report {
            partial: true,
            cancelled: true,
            ..Default::default()
        });
        assert!(s.report_text(11).is_none());
        s.fail_query("Owner target changed".into());
        assert!(s.report_text(11).is_none());
        s.set_report(Report::default());
        let empty = s.report_text(11).unwrap();
        assert!(empty.contains(fm_settings::localization::tr(
            "当前检查范围内未发现占用进程"
        )));
        assert!(!empty.contains("PID 301"));
    }

    #[test]
    fn refresh_and_retry_never_add_new_or_reused_processes_to_a_selection() {
        let mut s = loaded();
        assert_eq!(
            s.selected().map(Owner::key).collect::<Vec<_>>(),
            [(301, 1), (302, 2)]
        );
        s.chosen.remove(&(302, 2));
        s.confirm_end = Some(EndRequest {
            token: 9,
            owners: s.chosen.clone(),
        });
        s.set_report(Report {
            owners: vec![
                owner(301, 1, true),
                owner(302, 2, true),
                owner(303, 3, true),
                owner(304, 4, true),
            ],
            ..Default::default()
        });
        assert!(s.confirm_end.is_none());
        assert_eq!(s.selected().map(Owner::key).collect::<Vec<_>>(), [(301, 1)]);
        s.fail_query("unavailable".into());
        s.set_report(Report {
            owners: vec![
                owner(301, 51, true),
                owner(302, 2, true),
                owner(304, 4, true),
            ],
            ..Default::default()
        });
        assert_eq!(s.selected().count(), 0);
        assert!(s.chosen.is_empty());
    }
}
