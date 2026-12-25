mod context_selector;
mod form;
mod install_hint;
mod k8s_header;
mod kv_create_form;
mod language;
mod loading;
mod namespace_selector;
mod page;
mod process_view;
mod sparkline;
mod spinning_icon;

pub use context_selector::render_context_selector;
pub use form::{choice_field, form_field, form_section, switch_field, text_field};
pub use install_hint::{render_error_panel, render_install_hint};
pub use k8s_header::{header_title, render_k8s_header, render_page_header};
pub use kv_create_form::{KvCreateDialog, KvResourceKind};
pub use language::detect_language_from_path;
pub use loading::{render_error, render_k8s_error, render_loading};
pub use namespace_selector::render_namespace_selector;
pub use page::{
  HEADER_HEIGHT, PAGE_INSET, PageHeader, Tone, empty_state, link_chip, meta_chip, setting_group, setting_row,
  status_dot, toolbar_button,
};
pub use process_view::ProcessView;
pub use sparkline::Sparkline;
pub use spinning_icon::{spinning_loader, spinning_loader_circle};
