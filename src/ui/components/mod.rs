mod context_selector;
mod file_explorer;
mod form;
mod install_hint;
mod k8s_header;
mod kv_create_form;
mod loading;
mod namespace_selector;
mod page;
mod process_view;
mod sparkline;
mod spinning_icon;

pub use context_selector::render_context_selector;
pub use file_explorer::{FileExplorer, FileExplorerConfig, FileExplorerState, detect_language_from_path};
pub use form::{form_field, form_section};
pub use install_hint::{render_error_panel, render_install_hint};
pub use k8s_header::{header_title, render_k8s_header, render_page_header};
pub use kv_create_form::{KvCreateDialog, KvResourceKind};
pub use loading::{render_error, render_k8s_error, render_loading};
pub use namespace_selector::render_namespace_selector;
pub use page::{
  HEADER_HEIGHT, PAGE_INSET, PageHeader, ResourceRow, Tone, empty_state, icon_tile, link_chip, meta_chip, meta_line,
  row_action, search_bar, section_label, setting_group, setting_row, status_badge, status_dot, toolbar_button,
};
pub use process_view::ProcessView;
pub use sparkline::Sparkline;
pub use spinning_icon::{spinning_loader, spinning_loader_circle};
