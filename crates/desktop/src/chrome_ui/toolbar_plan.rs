//! One measured command list for production, customization and overflow.
use crate::{ui_catalog,ui_style};
use fm_contracts::ThemeSnapshot;
use fm_settings::{ToolbarAction,toolbar_layout::{Plan,default_show_text}};
use gpui::*;
pub const FILTER_LABEL:&str="筛选";
pub(crate) const RECYCLE_ACTIONS: [&str; 3] = ["recycle-empty", "recycle-restore", "recycle-refresh"];

pub(crate) fn overflow_key(key: &str) -> Option<&'static str> {
    fm_settings::toolbar_layout::ITEM_KEYS.into_iter()
        .find(|candidate| *candidate == key)
}

pub(crate) fn toolbar_item(toolbar: &fm_settings::Toolbar, key: &str, primary: bool) -> fm_settings::toolbar_layout::Item {
    let mut item = toolbar.item(key);
    if primary && (default_show_text(key) || key == "recycle-empty")
        && !toolbar.items.iter().any(|saved| saved.key == key)
    {
        item.show_text = true;
    }
    item
}
fn label_width(label:&str,t:&ThemeSnapshot,window:&Window,font_size:f32)->f32 {
    let text:SharedString=label.to_owned().into();
    let run=TextRun {len:text.len(),font:ui_style::font(t),color:rgb(t.text).into(),background_color:None,underline:None,strikethrough:None};
    f32::from(window.text_system().shape_line(text,px(font_size),&[run],None).width)
}
pub fn filter_width(t:&ThemeSnapshot,window:&Window)->f32 {
    let m=super::metrics(t);
    (super::ChromeRoles::TOOLBAR_ICON_SLOT+label_width(fm_settings::localization::tr(FILTER_LABEL),t,window,super::ChromeRoles::TOOLBAR_LABEL)+super::ChromeRoles::CHEVRON+m.gap*3.).max(super::action_min_width(t))
}
/// Natural action width before physical-pixel rounding. Margin is outside min-width.
fn action_width(icon: f32, padding: f32, minimum: f32, label: Option<f32>,
    chevron: Option<f32>, child_gap: f32, margin: f32) -> f32 {
    let children = 1 + label.is_some() as usize + chevron.is_some() as usize;
    (icon + padding * 2. + label.unwrap_or(0.) + chevron.unwrap_or(0.)
        + child_gap * children.saturating_sub(1) as f32).max(minimum) + margin
}
#[derive(Clone, Copy)]
struct LayoutItem { width: f32, right: bool, visible: bool, menu_only: bool }
#[derive(Clone, Copy)]
struct SlotBudget { width: f32, padding: f32, group_gap: f32, item_gap: f32, more_width: f32 }
#[derive(Default)]
struct SlotPlan { primary: Vec<usize>, overflow: Vec<usize>, more: bool }
fn nonnegative(value: f32) -> f64 { if value.is_finite() {value.max(0.) as f64} else {0.} }
fn group_width(items: &[LayoutItem], primary: &[usize], right: bool, gap: f32) -> f64 {
    let mut count=0usize;let mut width=0.;
    for &index in primary {if items[index].right==right {count+=1;width+=items[index].width as f64;}}
    width + nonnegative(gap) * count.saturating_sub(1) as f64
}
/// This matches toolbar_with_overflow: only present groups consume a parent gap.
fn row_width(items: &[LayoutItem], primary: &[usize], more: bool, budget: SlotBudget) -> f64 {
    let left=primary.iter().any(|&index|!items[index].right);
    let right=primary.iter().any(|&index|items[index].right);
    let groups=left as usize+right as usize+more as usize;
    nonnegative(budget.padding)*2. + group_width(items,primary,false,budget.item_gap)
        + group_width(items,primary,true,budget.item_gap)
        + (if more {nonnegative(budget.more_width)} else {0.})
        + nonnegative(budget.group_gap)*groups.saturating_sub(1) as f64
}
fn fit_slots(items: &[LayoutItem], budget: SlotBudget, configured_more: bool) -> SlotPlan {
    let mut plan=SlotPlan {more:configured_more,..Default::default()};
    for (index,item) in items.iter().enumerate().filter(|(_,item)|item.visible) {
        if configured_more && item.menu_only {plan.overflow.push(index);} else {plan.primary.push(index);}
    }
    // The renderer retains its existing right-group cap, so fit it explicitly too.
    let right_limit=(nonnegative(budget.width)-nonnegative(budget.padding)*2.).max(0.)*0.56;
    while group_width(items,&plan.primary,true,budget.item_gap)>right_limit {
        let Some(at)=plan.primary.iter().rposition(|&index|items[index].right) else {break;};
        plan.overflow.push(plan.primary.remove(at));plan.more=true;
    }
    while row_width(items,&plan.primary,plan.more,budget)>nonnegative(budget.width) {
        let Some(index)=plan.primary.pop() else {break;};
        plan.overflow.push(index);plan.more=true;
    }
    plan.overflow.sort_unstable();
    plan
}
/// Only the local toolbar routes Delete through the permanent-delete preference.
/// Keep the label used by layout, tooltips and screen readers in sync.
pub(crate) fn operation_label(key: &str, fallback: &'static str, permanent: bool) -> &'static str {
    if key == "toolbar-recycle" && permanent {
        fm_settings::localization::tr("operation.permanent_delete")
    } else {
        fallback
    }
}

pub fn measured_plan(mut toolbar:fm_settings::Toolbar,width:f32,t:&ThemeSnapshot,window:&Window,is_primary:bool,alphabet:bool,recycle:bool,permanent:bool)->(Vec<&'static str>,Plan,bool,fm_settings::Toolbar) {
    let m=if is_primary {super::metrics(t)} else {ui_style::Metrics::new(t)};
    if is_primary {
        for key in fm_settings::toolbar_layout::ITEM_KEYS.into_iter().filter(|key| default_show_text(key)) {
            if !toolbar.items.iter().any(|item| item.key == key) {
                toolbar.items.push(toolbar_item(&toolbar, key, true));
            }
        }
        if toolbar.item("menu").visible {
            for action in [ToolbarAction::CopyTarget,ToolbarAction::MoveTarget,ToolbarAction::SearchWindow,ToolbarAction::Theme] {
                if !toolbar.items.iter().any(|item|item.key==action.key(false))&&!toolbar.hidden.contains(&action){toolbar.hidden.push(action);}
            }
        }
    }
    let mut keys=vec!["toolbar-new-folder","toolbar-cut","toolbar-copy","toolbar-paste","toolbar-rename","toolbar-recycle"];
    keys.extend(toolbar.order.iter().filter(|a|!matches!(a,ToolbarAction::Refresh|ToolbarAction::Parent|ToolbarAction::Settings)).map(|a|a.key(false)));
    if is_primary {keys.extend(["folder-size-menu","show-hidden-files","filter-menu","sort-menu","collection","view-menu","new-file-window","split-workspace","preview-pane"]);}
    else {keys.extend(["sort-menu","collection","view-menu","show-hidden-files","preview-pane"]);}
    if alphabet {
        let after = keys.iter().position(|key| *key == "sort-menu").map_or(keys.len(), |index| index + 1);
        keys.insert(after, crate::alphabet_rail::TOOLBAR_KEY);
    }
    toolbar.order_keys(&mut keys);
    if recycle {
        keys.retain(|key| matches!(*key, "filter-menu" | "sort-menu" | "collection" | "split-workspace"));
        keys.splice(0..0, RECYCLE_ACTIONS);
        // Each group already scrolls horizontally in the shared row.
        let plan = Plan {
            primary: keys.iter().filter(|key| toolbar.item(key).visible).map(|&key| key.into()).collect(),
            overflow: Vec::new(),
        };
        return (keys, plan, false, toolbar);
    }
    let configured_more=toolbar.item("menu").visible;
    if toolbar.validate().is_err() {return (keys,Plan::default(),configured_more,toolbar);}
    let measured_width=|key:&'static str| {
        if key == crate::alphabet_rail::TOOLBAR_KEY {
            let item = toolbar.item(key);
            return crate::alphabet_rail::TOOLBAR_WIDTH + if item.text_visible() {
                5. + label_width(item.display_text(fm_settings::localization::tr("字母定位")), t, window, 11.)
            } else { 0. };
        }
        let item=toolbar_item(&toolbar,key,is_primary);let spec=ui_catalog::from_action_key(key).expect("catalog toolbar key").spec();
        let label=item.display_text(toolbar_label(key, operation_label(key, spec.label, permanent), t, is_primary));
        let text=item.text_visible().then(||label_width(label,t,window,if is_primary {super::ChromeRoles::TOOLBAR_LABEL}else{t.font_size}));
        let chevron=(is_primary&&(key=="split-workspace" || (item.text_visible()&&matches!(key,"toolbar-new-folder"|"sort-menu"|"view-menu"|"filter-menu")))).then_some(super::ChromeRoles::CHEVRON);
        let new=is_primary&&key=="toolbar-new-folder";
        let icon_width = if !item.icon_visible() { 0. } else if is_primary { super::ChromeRoles::TOOLBAR_ICON_SLOT } else { m.command_icon_size };
        let measured=action_width(icon_width,
            m.gap*0.75,if is_primary{super::action_min_width(t)}else{m.control_height},
            text,chevron,if new {m.gap}else{m.gap*0.75},if new {4.}else{0.});
        let scale=window.scale_factor();
        if scale.is_finite() && scale>0. {(measured*scale).ceil()/scale} else {measured.ceil()}
    };
    let measure_item = |key| LayoutItem {width:measured_width(key),right:toolbar.group_for(key)==Some(1),
        visible:toolbar.item(key).visible,menu_only:toolbar.hidden.iter().any(|action|action.key(false)==key)};
    let items=keys.iter().copied().map(measure_item).collect::<Vec<_>>();
    let chrome=super::metrics(t);
    let budget=SlotBudget {width,padding:chrome.gap,group_gap:chrome.gap,
        item_gap:super::ChromeRoles::TOOL_GAP,more_width:measured_width("menu")};
    let slots=fit_slots(&items,budget,configured_more);
    let mut plan=Plan {primary:slots.primary.iter().map(|&index|keys[index].into()).collect(),
        overflow:slots.overflow.iter().map(|&index|keys[index].into()).collect()};
    if slots.more {
        for action in toolbar.order.iter().filter(|a|matches!(a,ToolbarAction::Refresh|ToolbarAction::Parent|ToolbarAction::Settings)) {
            if toolbar.hidden.contains(action)&&toolbar.item(action.key(false)).visible {plan.overflow.push(action.key(false).into());}
        }
    }
    (keys,plan,slots.more,toolbar)
}
pub(crate) fn toolbar_label<'a>(key: &str, default: &'a str, theme: &ThemeSnapshot, primary: bool) -> &'a str {
    use fm_settings::localization::tr;
    match key {
        "theme" | "overflow-theme" => tr(if theme.skin == fm_contracts::Skin::Dark {
            "切换到浅色模式"
        } else {
            "切换到深色模式"
        }),
        "toolbar-new-folder" if primary => tr("新建"),
        _ => default,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn permission_retry_toolbar_distinguishes_permanent_deletion_from_recycling() {
        let recycle = fm_settings::localization::tr("移到回收站");
        let permanent = fm_settings::localization::tr("operation.permanent_delete");
        assert_ne!(permanent, recycle);
        assert_eq!(super::operation_label("toolbar-recycle", recycle, true), permanent);
        assert_eq!(super::operation_label("toolbar-recycle", recycle, false), recycle);
        assert_eq!(super::operation_label("toolbar-copy", "copy", true), "copy");
    }

    use super::{action_width,fit_slots,row_width,LayoutItem,SlotBudget};
    fn item(width:f32,right:bool)->LayoutItem {LayoutItem {width,right,visible:true,menu_only:false}}
    fn budget(width:f32)->SlotBudget {SlotBudget {width,padding:6.,group_gap:6.,item_gap:2.,more_width:34.}}
    #[test]
    fn new_width_includes_its_real_child_gaps_and_margin_outside_minimum() {
        assert_eq!(action_width(22.,4.5,34.,Some(26.),Some(9.),6.,4.),82.);
        assert_eq!(action_width(22.,4.5,34.,None,None,6.,4.),38.);
        assert_eq!(action_width(22.,4.5,34.,Some(26.),Some(9.),4.5,0.),75.);
    }
    #[test]
    fn exact_group_and_more_spacing_moves_one_command_before_the_fixed_slot_can_clip() {
        let items=[item(34.,false),item(34.,true)];
        let exact=fit_slots(&items,budget(126.),true);
        assert_eq!(exact.primary,vec![0,1]);assert!(exact.overflow.is_empty());
        assert_eq!(row_width(&items,&exact.primary,exact.more,budget(126.)),126.);
        let below=fit_slots(&items,budget(125.),true);
        assert_eq!(below.primary,vec![0]);assert_eq!(below.overflow,vec![1]);assert!(below.more);
        assert!(row_width(&items,&below.primary,below.more,budget(125.))<=125.);
    }
    #[test]
    fn hidden_more_is_a_transient_fallback_and_never_hides_a_configured_command() {
        let items=[item(50.,false),item(40.,true),item(40.,true)];
        let wide=fit_slots(&items,budget(500.),false);assert!(!wide.more);assert_eq!(wide.primary,vec![0,1,2]);
        let narrow=fit_slots(&items,budget(140.),false);assert!(narrow.more);assert!(!narrow.overflow.is_empty());
        let mut all=narrow.primary.clone();all.extend(&narrow.overflow);all.sort_unstable();assert_eq!(all,vec![0,1,2]);
        let restored=fit_slots(&items,budget(500.),false);assert!(!restored.more);assert_eq!(restored.primary,wide.primary);
    }
    #[test]
    fn every_visible_identity_is_retained_once_across_orders_and_exact_width_boundaries() {
        for reversed in [false,true] {for menu in [false,true] {for width in 46..601 {
            let mut items=vec![item(82.,false),item(34.,false),item(75.,true),item(63.,true),item(75.,true),item(34.,true)];
            items[1].visible=false;items[3].menu_only=true;if reversed {items.reverse();}
            let plan=fit_slots(&items,budget(width as f32),menu);
            let mut all=plan.primary.clone();all.extend(&plan.overflow);all.sort_unstable();
            let expected=items.iter().enumerate().filter_map(|(i,x)|x.visible.then_some(i)).collect::<Vec<_>>();
            assert_eq!(all,expected);assert!(row_width(&items,&plan.primary,plan.more,budget(width as f32))<=width as f64);
            assert!(plan.overflow.is_empty()||plan.more);
        }}}
    }
    #[test]
    fn empty_groups_do_not_charge_phantom_parent_gaps_and_right_cap_still_fits() {
        let only_more=fit_slots(&[],budget(46.),true);assert_eq!(row_width(&[],&only_more.primary,true,budget(46.)),46.);
        let items=[item(75.,true),item(75.,true)];let plan=fit_slots(&items,budget(200.),false);
        assert!(plan.more);assert_eq!(plan.primary,vec![0]);assert_eq!(plan.overflow,vec![1]);
        assert!(row_width(&items,&plan.primary,plan.more,budget(200.))<=200.);
    }
}
