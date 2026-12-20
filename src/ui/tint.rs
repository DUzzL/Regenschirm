//! Linux re-export of the platform-free tone classification (see
//! `regenschirm_core::tone`). Thresholds, CSS class names and color helpers live
//! in core so the GTK UI, background checks and other frontends agree.

pub use regenschirm_core::tone::*;
