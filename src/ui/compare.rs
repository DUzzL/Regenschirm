//! Side-by-side five-day comparison of saved places, opened from the location
//! popover. Comparison runs on the blocking pool and renders cards on the GTK
//! main thread.

use super::{condition_text, weather_icon};
use crate::i18n::tr;
use crate::settings::Settings;
use crate::units::Units;
use adw::prelude::*;
use chrono::Datelike;

/// Open the compare dialog. Data collection is blocking (cached API reads), so
/// it runs on a worker thread and fills the already-presented window when done.
pub fn show(parent: &adw::ApplicationWindow, settings: Settings, units: Units, tz: String) {
    let win = adw::Window::builder()
        .title(tr("Compare places"))
        .transient_for(parent)
        .default_width(520)
        .default_height(560)
        .build();
    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    toolbar.add_top_bar(&header);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    let spinner = gtk::Spinner::new();
    spinner.start();
    spinner.set_size_request(32, 32);
    content.append(&spinner);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_vexpand(true);
    scroll.set_child(Some(&content));
    toolbar.set_content(Some(&scroll));
    win.set_content(Some(&toolbar));
    win.present();

    let places = regenschirm_core::location::parse_saved(&settings.string("saved-locations"));
    let extend = settings.boolean("horizon-extend");
    let confidence = settings.boolean("confidence-band");
    // Settings and timezone are snapshotted before the worker starts; the
    // spinner is already visible so the window opens immediately.
    glib::MainContext::default().spawn_local(async move {
        let result = gio::spawn_blocking(move || {
            regenschirm_core::compare::compare_places(
                crate::cache::instance(),
                &places,
                &tz,
                true,
                extend,
                confidence,
                chrono::Utc::now(),
            )
        })
        .await
        .unwrap_or_default();
        while let Some(child) = content.first_child() {
            content.remove(&child);
        }
        if result.is_empty() {
            let label = gtk::Label::new(Some(&tr("No saved places")));
            label.add_css_class("dim-label");
            content.append(&label);
            return;
        }
        for place in result {
            let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
            card.add_css_class("card");
            card.set_margin_top(2);
            card.set_margin_bottom(2);
            let head = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            head.set_margin_top(10);
            head.set_margin_bottom(4);
            head.set_margin_start(12);
            head.set_margin_end(12);
            let icon = gtk::Image::from_icon_name(weather_icon(place.icon.as_deref()));
            icon.set_pixel_size(28);
            head.append(&icon);
            let name = gtk::Label::new(Some(&place.name));
            name.add_css_class("heading");
            name.set_xalign(0.0);
            name.set_hexpand(true);
            head.append(&name);
            if place.alert_count > 0 {
                let badge = gtk::Label::new(Some(&place.alert_count.to_string()));
                badge.add_css_class("alert-badge");
                if place.has_civil_alert {
                    badge.add_css_class("alert-badge-civil");
                } else if let Some(severity) = place.max_alert_severity.as_deref() {
                    let class = match severity {
                        "extreme" => "alert-badge-extreme",
                        "severe" => "alert-badge-severe",
                        "moderate" => "alert-badge-moderate",
                        "minor" => "alert-badge-minor",
                        _ => "",
                    };
                    if !class.is_empty() {
                        badge.add_css_class(class);
                    }
                }
                let description = format!("{} · {}", place.alert_count, tr("Warnings"));
                badge.set_tooltip_text(Some(&description));
                badge.update_property(&[gtk::accessible::Property::Label(&description)]);
                badge.set_valign(gtk::Align::Center);
                head.append(&badge);
            }
            let mut summary = Vec::new();
            if let Some(t) = place.temperature {
                summary.push(units.temperature(t));
            }
            if let Some(c) = place.condition.as_deref() {
                summary.push(condition_text(Some(c)));
            }
            let temp = gtk::Label::new(Some(&summary.join(" · ")));
            temp.add_css_class("numeric");
            head.append(&temp);
            card.append(&head);

            if !place.days.is_empty() {
                let days = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                days.set_homogeneous(true);
                days.set_margin_start(12);
                days.set_margin_end(12);
                days.set_margin_bottom(10);
                for day in place.days {
                    let col = gtk::Box::new(gtk::Orientation::Vertical, 2);
                    let weekday = gtk::Label::new(Some(&crate::ui::weekday_short(day.date.weekday())));
                    weekday.add_css_class("caption");
                    weekday.add_css_class("dim-label");
                    col.append(&weekday);
                    let day_icon = gtk::Image::from_icon_name(weather_icon(day.icon.as_deref()));
                    day_icon.set_pixel_size(22);
                    col.append(&day_icon);
                    let high = day
                        .tmax
                        .map(|t| units.temperature_value(t))
                        .unwrap_or_else(|| "–".into());
                    let low = day
                        .tmin
                        .map(|t| units.temperature_value(t))
                        .unwrap_or_else(|| "–".into());
                    let temps = gtk::Label::new(Some(&format!("{high}° / {low}°")));
                    temps.add_css_class("caption");
                    temps.add_css_class("numeric");
                    col.append(&temps);
                    if day.precip_known {
                        let precip = gtk::Label::new(Some(&units.precip(day.precip_sum)));
                        precip.add_css_class("caption");
                        precip.add_css_class("dim-label");
                        precip.add_css_class("numeric");
                        col.append(&precip);
                    }
                    days.append(&col);
                }
                card.append(&days);
            }
            content.append(&card);
        }
    });
}
