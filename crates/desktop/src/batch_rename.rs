use super::*;
mod workbench;

pub(super) struct Form {
    pub request: FileRequest,
    pub generation: u64,
    pub inputs: Vec<Entity<input::Input>>,
    regex: bool,
    match_case: bool,
    extension: bool,
    case: RenameCase,
    number_position: Option<fm_contracts::RenameNumberPosition>,
    plan: Option<std::sync::Arc<RenamePlan>>,
    last: Option<RenameRule>,
    deadline: Option<Instant>,
    cancel: Cancel,
    notice: String,
    review: workbench::Review,
}

impl Form {
    fn composing(&self, cx: &App) -> bool {
        self.inputs.iter().any(|input| input.read(cx).buffer.marked.is_some())
    }

    fn reset_inputs(inputs: &[Entity<input::Input>], cx: &mut Context<Browser>) {
        for (index, input) in inputs.iter().enumerate() {
            input.update(cx, |input, cx| {
                let text = match index {
                    5 => "1",
                    6 => "2",
                    7 => " - ",
                    _ => "",
                };
                input.buffer = TextBuffer { text: text.into(), ..Default::default() };
                cx.notify();
            });
        }
    }
}

fn plan_can_apply(plan: &RenamePlan, rule: &RenameRule) -> bool {
    plan.rule == *rule && plan.valid() && plan.targets.iter().any(|target| !target.unchanged)
}

impl Browser {
    pub(super) fn cancel_batch_rename(&mut self) {
        if let Some(form)=self.batch_rename.take() {form.cancel.cancel();}
    }
    pub(super) fn open_batch_rename(&mut self, request: FileRequest, cx: &mut Context<Self>) {
        if request.captured.sources.is_empty() {
            self.operation_error(fm_settings::localization::tr("先选择要重命名的对象").into(), cx);
            return;
        }
        if let Some(old) = self.batch_rename.take() {
            old.cancel.cancel()
        }
        let theme = self.theme.clone();
        let labels = [
            fm_settings::localization::tr("查找或正则"),
            fm_settings::localization::tr("替换"),
            fm_settings::localization::tr("统一名称（可空）"),
            fm_settings::localization::tr("前缀"),
            fm_settings::localization::tr("后缀"),
            fm_settings::localization::tr("编号起点"),
            fm_settings::localization::tr("编号宽度"),
            fm_settings::localization::tr("分隔符"),
        ];
        let inputs = labels
            .iter()
            .map(|label| cx.new(|cx| input::Input::new(label, theme.clone(), cx)))
            .collect::<Vec<_>>();
        Form::reset_inputs(&inputs, cx);
        record(
            serde_json::json!({"event":"batch_rename_opened","request":request.captured.id,"captured":request.captured,"active_session":self.tabs[self.active].session.id}),
        );
        self.batch_rename = Some(Form {
            request,
            generation: 0,
            inputs,
            regex: false,
            match_case: false,
            extension: false,
            case: RenameCase::Preserve,
            number_position: None,
            plan: None,
            last: None,
            deadline: None,
            cancel: Cancel::default(),
            notice: fm_settings::localization::tr("等待最新规则预览").into(),
            review: workbench::Review::new(cx.focus_handle()),
        });
        self.naming = None;
        self.menu = false;
        cx.notify();
    }
    fn batch_rule_at(&self, cx: &App) -> Result<RenameRule, String> {
        let f = self.batch_rename.as_ref().ok_or(fm_settings::localization::tr("批量重命名已关闭"))?;
        let text = f
            .inputs
            .iter()
            .map(|i| i.read(cx).buffer.text.clone())
            .collect::<Vec<_>>();
        let number_start = if f.number_position.is_none() {
            None
        } else {
            Some(
                text[5]
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| fm_settings::localization::tr("编号起点必须为0至1000000000"))?,
            )
        };
        let number_width = if number_start.is_some() {
            text[6].trim().parse::<u8>()
                .map_err(|_| fm_settings::localization::tr("编号宽度必须为0至10"))?
        } else {
            0
        };
        Ok(RenameRule {
            base_name: (!text[2].is_empty()).then(|| text[2].clone()),
            find: if f.regex {
                String::new()
            } else {
                text[0].clone()
            },
            replace: text[1].clone(),
            case_sensitive: f.match_case,
            prefix: text[3].clone(),
            suffix: text[4].clone(),
            regex: if f.regex { Some(text[0].clone()) } else { None },
            regex_replacement: text[1].clone(),
            number_start,
            number_width,
            number_position: f.number_position.unwrap_or_default(),
            number_separator: if number_start.is_some() { text[7].clone() } else { String::new() },
            include_extension: f.extension,
            case: f.case,
        })
    }
    fn toggle_batch_numbering(&mut self, position: fm_contracts::RenameNumberPosition, cx: &mut Context<Self>) {
        if let Some(form) = self.batch_rename.as_mut() {
            form.number_position = (form.number_position != Some(position)).then_some(position);
            cx.notify();
        }
    }
    pub(super) fn batch_tick(&mut self, cx: &mut Context<Self>) {
        if self.batch_rename.is_none() {
            return;
        }
        let rule = match self.batch_rule_at(cx) {
            Ok(r) => r,
            Err(e) => {
                let f = self.batch_rename.as_mut().unwrap();
                let changed = f.notice != e || f.last.is_some();
                if f.last.take().is_some() {
                    f.generation += 1;
                }
                f.deadline = None;
                f.plan = None;
                f.cancel.cancel();
                f.notice = e;
                if changed {
                    cx.notify();
                }
                return;
            }
        };
        let f = self.batch_rename.as_mut().unwrap();
        if f.last.as_ref() != Some(&rule) {
            f.last = Some(rule.clone());
            f.generation += 1;
            f.cancel.cancel();
            f.cancel = Cancel::default();
            f.plan = None;
            f.deadline = Some(Instant::now() + Duration::from_millis(150));
            f.notice = fm_settings::localization::tr("等待最新规则预览").into();
            cx.notify();
        }
        if f.deadline.is_some_and(|d| Instant::now() >= d) {
            match self.runtime.batch_preview(
                f.request.captured.id,
                f.generation,
                f.request.captured.sources.clone(),
                rule,
                f.cancel.clone(),
            ) {
                Ok(()) => {
                    f.deadline = None;
                    f.notice = fm_settings::localization::tr("预览读取中").into();
                    record(
                        serde_json::json!({"event":"batch_preview_requested","request":f.request.captured.id,"generation":f.generation}),
                    );
                }
                Err(e) => {
                    f.notice = e;
                    f.deadline = Some(Instant::now() + Duration::from_millis(250));
                }
            }
            cx.notify();
        }
    }
    pub(super) fn accept_batch_preview(
        &mut self,
        request: u64,
        generation: u64,
        result: Result<RenamePlan, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(f) = self.batch_rename.as_mut().filter(|f| {
            f.request.captured.id == request
                && f.generation == generation
                && !f.cancel.is_cancelled()
        }) else {
            record(
                serde_json::json!({"event":"batch_preview_stale","request":request,"generation":generation}),
            );
            return;
        };
        record(
            serde_json::json!({"event":"batch_preview_terminal","request":request,"generation":generation,"result":result}),
        );
        match result {
            Ok(plan) => {
                f.notice = if plan.valid() {
                    fm_settings::localization::format("{}项预览 · {}项更名 · 一组撤销", &[("0", format!("{}", plan.targets.len())), ("1", format!("{}", plan.targets.iter().filter(|t| !t.unchanged).count()))])
                } else {
                    fm_settings::localization::tr("计划存在错误，原对象保持不动").into()
                };
                f.plan = Some(std::sync::Arc::new(plan))
            }
            Err(e) => {
                f.plan = None;
                f.notice = e;
            }
        }
        cx.notify();
    }
    fn apply_batch(&mut self, cx: &mut Context<Self>) {
        if self.batch_rename.as_ref().is_some_and(|form| form.composing(cx)) {
            return;
        }
        let rule = match self.batch_rule_at(cx) {
            Ok(r) => r,
            Err(e) => {
                self.operation_error(e, cx);
                return;
            }
        };
        let Some(f) = self.batch_rename.as_ref() else {
            return;
        };
        let Some(plan) = &f.plan else {
            self.operation_error(fm_settings::localization::tr("等待最新预览完成").into(), cx);
            return;
        };
        if !plan_can_apply(plan, &rule) {
            self.operation_error(fm_settings::localization::tr("计划无效、过期或没有更名项").into(), cx);
            return;
        }
        let mut request = f.request.clone();
        request.command = FileCommand::BatchRename {
            rule,
            targets: plan.targets.clone(),
        };
        let f = self.batch_rename.take().unwrap();
        f.cancel.cancel();
        record(
            serde_json::json!({"event":"batch_rename_applied","request":request,"active_session":self.tabs[self.active].session.id}),
        );
        self.operations.update(cx, |h, cx| h.request(request, cx));
        cx.notify();
    }
    fn reset_batch(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.batch_rename.as_mut() {
            Form::reset_inputs(&f.inputs, cx);
            f.number_position = None;
            f.regex = false;
            f.extension = false;
            f.match_case = false;
            f.case = RenameCase::Preserve;
        }
        cx.notify();
    }
}
