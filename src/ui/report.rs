//! Full provider weather report dialog (e.g. DWD situation or NWS AFD), opened
//! from the "Now" card. The report has already been fetched into `State`; this
//! module only renders it.

use super::details::text_label;
use crate::api;
use crate::i18n::{tr, tr_fmt};
use crate::report::DwdReport;
use crate::units::Units;
use adw::prelude::*;

/// Present a read-only report dialog with a copy action.
pub fn show_dialog(parent: &adw::ApplicationWindow, report: &DwdReport, units: Units) {
    let title = if report.area_name.is_empty() {
        tr("Weather report")
    } else {
        tr_fmt("Weather report · {area}", &[("area", &report.area_name)])
    };
    let win = adw::PreferencesDialog::builder().title(&title).build();
    win.set_search_enabled(false);
    win.set_content_width(500);
    win.set_content_height(600);
    win.set_size_request(320, 280);

    let page = adw::PreferencesPage::new();

    let share_text = regenschirm_core::report::format_share_text(report, &units);
    let actions = adw::PreferencesGroup::new();
    let copy_row = adw::ActionRow::new();
    copy_row.set_title(&tr("Copy report"));
    copy_row.set_activatable(false);
    let copy_btn = gtk::Button::new();
    copy_btn.set_icon_name("edit-copy-symbolic");
    let copy_label = tr("Copy");
    copy_btn.set_tooltip_text(Some(&copy_label));
    copy_btn.add_css_class("flat");
    copy_btn.set_valign(gtk::Align::Center);
    copy_btn.update_property(&[gtk::accessible::Property::Label(&copy_label)]);
    // Weak target: the button's click closure would otherwise keep the dialog
    // alive through its page and row.
    let dialog = win.downgrade();
    copy_btn.connect_clicked(move |_| {
        if let Some(display) = gtk::gdk::Display::default() {
            display.clipboard().set_text(&share_text);
            if let Some(dialog) = dialog.upgrade() {
                dialog.add_toast(adw::Toast::new(&tr("Copied to clipboard")));
            }
        }
    });
    copy_row.add_suffix(&copy_btn);
    actions.add(&copy_row);
    page.add(&actions);

    let mut meta = Vec::new();
    if !report.headline.is_empty() {
        meta.push(report.headline.clone());
    }
    if !report.area_name.is_empty() {
        meta.push(report.area_name.clone());
    }
    if !report.office.is_empty() {
        let issued = api::parse_ts(&report.issued)
            .map(|ts| units.clock(&ts))
            .unwrap_or_default();
        meta.push(if issued.is_empty() {
            report.office.clone()
        } else {
            format!("{} · {}", report.office, issued)
        });
    }

    if !report.synoptic.is_empty() {
        let g = adw::PreferencesGroup::new();
        g.set_title(&tr("Synoptic situation"));
        if !meta.is_empty() {
            g.set_description(Some(&glib::markup_escape_text(&meta.join(" · "))));
        }
        g.add(&text_label(&report.synoptic));
        page.add(&g);
    }

    for f in &report.forecasts {
        let g = adw::PreferencesGroup::new();
        g.set_title(&glib::markup_escape_text(&f.title));
        g.add(&text_label(&f.text));
        page.add(&g);
    }

    if !report.warn_short.is_empty() || !report.warn_medium.is_empty() {
        let g = adw::PreferencesGroup::new();
        g.set_title(&tr("Warning outlook"));
        if !report.warn_short.is_empty() {
            g.add(&text_label(&report.warn_short));
        }
        if !report.warn_medium.is_empty() {
            g.add(&text_label(&report.warn_medium));
        }
        page.add(&g);
    }

    win.add(&page);
    win.present(Some(parent));
}
