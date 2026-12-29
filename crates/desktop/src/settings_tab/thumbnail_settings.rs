//! Real preference controls, using the shared settings row and toggle components.
use super::{appearance::SettingsUi, components::SettingsPickerOption, folder_presenter::FolderThumbnailPresenter};
use crate::Browser;
use fm_settings::{localization::tr, view_preferences::{ThumbnailFit, ThumbnailKind}};
use gpui::{prelude::*, *};

impl Browser {
    pub(super) fn render_thumbnail_preferences(
        &self, width: f32, page: Entity<SettingsUi>, window: &Window, cx: &mut Context<Self>,
    ) -> Div {
        let preferences = self.preferences.read(cx).prefs.view.thumbnails;
        let d = self.settings_design(cx);
        let gap = d.card_gap / 2.;
        let theme = self.theme.read(cx).clone();
        let mut sources = div().w(px(width)).min_w_0().max_w_full().flex_none()
            .flex().flex_row().flex_wrap().items_center()
            .gap_x(px(d.column_gap)).gap_y(px(gap));
        for (id, kind, label) in [
            (53980, ThumbnailKind::Folder, tr("文件夹")),
            (53981, ThumbnailKind::Image, tr("图片")),
            (53982, ThumbnailKind::Video, tr("thumbnail.media")),
            (53979, ThumbnailKind::Document, tr("thumbnail.documents")),
        ] {
            let checked = preferences.enabled(kind);
            let control = self.settings_toggle(id, label, checked, move |host, cx| {
                host.preferences.update(cx, |state, cx| state.change(|p| {
                    let current = p.view.thumbnails.enabled(kind);
                    p.view.thumbnails.set_enabled(kind, !current);
                }, cx));
            }, cx);
            let label_width = self.settings_text_width(label, d.field, FontWeight::MEDIUM, window, cx);
            let edge = d.control_height + gap;
            let option_width = label_width + d.toggle_width + gap;
            let show_cover = kind == ThumbnailKind::Folder && width >= option_width + edge + gap;
            let cover_width = if show_cover { edge + gap } else { 0. };
            let mut option = div().w(px((option_width + cover_width).min(width)))
                .min_w_0().max_w_full().min_h(px(d.control_height)).flex_none()
                .flex().flex_row().items_center().gap(px(gap));
            if show_cover {
                let photos = if checked {
                    ["filesmate/pia00407.jpg", "filesmate/pia18033.jpg", "filesmate/pia00405.jpg"]
                        .into_iter().enumerate().map(|(index, asset)| {
                            FolderThumbnailPresenter::example_photo(edge, 3, index, asset, &theme).into_any_element()
                        }).collect()
                } else { Vec::new() };
                option = option.child(FolderThumbnailPresenter::render_still(edge, &theme, photos));
            }
            sources = sources.child(option
                .child(self.settings_subtitle(label, cx).flex_1().truncate())
                .child(div().w(px(d.toggle_width)).flex_none().child(control)));
        }
        let persist_label = tr("thumbnail.cache.persist");
        let persist = self.settings_toggle(53986, persist_label, preferences.persist, |host, cx| {
            let enabled = host.preferences.update(cx, |state, cx| {
                state.change(|p| p.view.thumbnails.persist = !p.view.thumbnails.persist, cx);
                state.prefs.view.thumbnails.persist
            });
            fm_application::view_thumbnails::persist_thumbnails(enabled);
        }, cx);
        let selected = self.preferences.read(cx).prefs.view.thumbnail_fit;
        let fits = [
            (53983, ThumbnailFit::Contain, tr("thumbnail.fit.contain")),
            (53984, ThumbnailFit::Cover, tr("thumbnail.fit.cover")),
        ];
        let current = if selected == ThumbnailFit::Contain { fits[0].2 } else { fits[1].2 };
        let options = fits.into_iter().map(|(id, fit, title)| SettingsPickerOption {
            id,
            title: title.into(),
            selected: fit == selected,
            enabled: true,
            run: std::rc::Rc::new(move |host, cx| host.preferences.update(cx, |state, cx| {
                state.change(|p| p.view.thumbnail_fit = fit, cx);
            })),
        }).collect();
        let fit_label = tr("thumbnail.fit.label");
        let fit = self.settings_picker(53987, fit_label, current, options, page.clone(), cx);
        let mut limits = Vec::new();
        let limit_name = |mib: u32| match mib {
            0 => tr("thumbnail.limit.off").to_owned(),
            u32::MAX => tr("thumbnail.limit.unlimited").to_owned(),
            value => format!("{value} MiB"),
        };
        for (offset, network, label, selected) in [
            (0, false, tr("thumbnail.limit.local"), preferences.local_max_mib),
            (1, true, tr("thumbnail.limit.network"), preferences.network_max_mib),
        ] {
            let options = [0, 8, 64, 256, 1024, u32::MAX].into_iter().enumerate()
                .map(|(index, value)| SettingsPickerOption {
                    id: 53992 + offset * 8 + index as u64,
                    title: limit_name(value),
                    selected: selected == value,
                    enabled: true,
                    run: std::rc::Rc::new(move |host, cx| host.preferences.update(cx, |state, cx| {
                        state.change(|p| {
                            if network { p.view.thumbnails.network_max_mib = value; }
                            else { p.view.thumbnails.local_max_mib = value; }
                        }, cx);
                    })),
                }).collect();
            let title = limit_name(selected);
            let picker = self.settings_picker(53990 + offset, label, &title, options, page.clone(), cx);
            limits.push(self.settings_content_row(label, if network { tr("thumbnail.limit.network_hint") } else { "" },
                width, 172., picker, cx));
        }
        let mut body = div().w_full().min_w_0().flex_none().flex().flex_col().gap(px(gap))
            .child(sources)
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(fit_label, "", width, 172., fit, cx))
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(persist_label, "", width, d.toggle_width, persist, cx));
        for row in limits {
            body = body.child(self.settings_divider(cx)).child(row);
        }
        body
    }
}
