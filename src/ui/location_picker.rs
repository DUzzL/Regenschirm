//! City search results shared by the header location popover and the settings
//! window. Nominatim search is blocking and rate-limited in core, so it runs
//! on a worker thread; a generation counter drops responses for older queries.

use crate::i18n::tr;
use crate::location::{self, Place};
use adw::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

/// Search Nominatim on a worker thread and replace the rows in `results`.
/// `generation` discards answers from superseded searches.
pub fn search_into(
    query: String,
    lang: &'static str,
    results: &gtk::ListBox,
    generation: Rc<Cell<u64>>,
    on_selected: impl Fn(&Place) + 'static,
) {
    let n = generation.get() + 1;
    generation.set(n);
    let gen_check = generation.clone();
    let results = results.clone();
    let on_selected = Rc::new(on_selected);
    glib::MainContext::default().spawn_local(async move {
        // The core throttles Nominatim requests to one per second.
        let res = gio::spawn_blocking(move || location::search_city(&query, lang)).await;
        if gen_check.get() != n { return; }
        // Offline or blocked by Nominatim must not read as "no such place".
        let (places, failed) = match res { Ok(Ok(p)) => (p, false), _ => (Vec::new(), true) };
        while let Some(c) = results.first_child() { results.remove(&c); }
        if places.is_empty() {
            let row = adw::ActionRow::builder().use_markup(false).build();
            row.set_title(&tr(if failed { "Search failed. Check your connection." } else { "No results" }));
            results.append(&row);
        }
        for p in places {
            let row = adw::ActionRow::builder().use_markup(false).build();
            row.set_title(&p.name);
            row.set_subtitle(&format!("{:.3}, {:.3}", p.lat, p.lon));
            row.set_activatable(true);
            let on_selected = on_selected.clone();
            row.connect_activated(move |_| on_selected(&p));
            results.append(&row);
        }
        results.set_visible(true);
    });
}
