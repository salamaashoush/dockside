mod code;
mod form;
mod header;
mod install_hint;
mod language;
mod loading;
mod page;
mod sparkline;
mod spinning_icon;

pub use code::code_editor;
pub use form::{choice_field, form_field, form_row, form_rows, switch_field, text_field};
pub use header::{Scope, cluster_scopes, page_header, scopes};
pub use install_hint::render_install_hint;
pub use language::{detect_language_from_path, guess_language};
pub use loading::{render_error, render_k8s_error, render_loading};
pub use page::{PAGE_INSET, Tone, link_chip, meta_chip, status_dot};
pub use sparkline::Sparkline;
pub use spinning_icon::spinning_loader;
