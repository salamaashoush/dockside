//! Dialogs that create something. A form is described by its fields; how they
//! look, where errors go and how rows are added is the same in all of them.

mod values;

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
  ActiveTheme, IconName, Sizable, WindowExt,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{
  AnyElement, AnyView, App, Context, Div, Entity, PathPromptOptions, Render, SharedString, Subscription, Window, div,
  prelude::*, rems,
};

pub use values::{Errors, Reader, Value, Values, number, object_name, size};

use super::components::{form_row, form_rows};
use super::shell::DialogShell;

#[derive(Clone)]
enum Cell {
  Text(SharedString),
  /// May take several lines.
  Long(SharedString),
  Choice(&'static [&'static str]),
  Switch(&'static str),
}

/// One column of a [`Field::rows`].
#[derive(Clone)]
pub struct Column {
  cell: Cell,
  /// Of the space texts share.
  share: f32,
}

impl Column {
  pub fn text(placeholder: impl Into<SharedString>) -> Self {
    Self {
      cell: Cell::Text(placeholder.into()),
      share: 1.,
    }
  }

  pub fn long(placeholder: impl Into<SharedString>) -> Self {
    Self {
      cell: Cell::Long(placeholder.into()),
      share: 2.,
    }
  }

  pub fn choice(options: &'static [&'static str]) -> Self {
    Self {
      cell: Cell::Choice(options),
      share: 0.,
    }
  }

  pub fn switch(label: &'static str) -> Self {
    Self {
      cell: Cell::Switch(label),
      share: 0.,
    }
  }

  #[must_use]
  pub fn share(mut self, share: f32) -> Self {
    self.share = share;
    self
  }
}

#[derive(Clone)]
enum Kind {
  Text,
  /// Takes several lines.
  Long,
  /// Not shown as it is typed.
  Secret,
  /// A folder on this computer.
  Folder,
  Switch,
  Choice(&'static [&'static str]),
  Rows(Vec<Column>),
}

pub struct Field {
  key: &'static str,
  label: &'static str,
  hint: &'static str,
  placeholder: &'static str,
  /// What it starts with. A switch that is on has any text at all.
  value: String,
  suggestions: Vec<SharedString>,
  /// What rows of texts start with.
  rows: Vec<Vec<String>>,
  /// Only there while the choice with this key is this.
  only_with: Option<(&'static str, &'static str)>,
  kind: Kind,
}

impl Field {
  fn new(key: &'static str, label: &'static str, kind: Kind) -> Self {
    Self {
      key,
      label,
      hint: "",
      placeholder: "",
      value: String::new(),
      suggestions: Vec::new(),
      rows: Vec::new(),
      only_with: None,
      kind,
    }
  }

  pub fn text(key: &'static str, label: &'static str) -> Self {
    Self::new(key, label, Kind::Text)
  }

  pub fn long(key: &'static str, label: &'static str) -> Self {
    Self::new(key, label, Kind::Long)
  }

  pub fn secret(key: &'static str, label: &'static str) -> Self {
    Self::new(key, label, Kind::Secret)
  }

  pub fn folder(key: &'static str, label: &'static str) -> Self {
    Self::new(key, label, Kind::Folder)
  }

  pub fn switch(key: &'static str, label: &'static str) -> Self {
    Self::new(key, label, Kind::Switch)
  }

  /// One of a few. Starts with the first.
  pub fn choice(key: &'static str, label: &'static str, options: &'static [&'static str]) -> Self {
    let field = Self::new(key, label, Kind::Choice(options));
    field.value(options.first().copied().unwrap_or_default())
  }

  /// Any number of rows. There is always an empty one to fill in.
  pub fn rows(key: &'static str, label: &'static str, columns: Vec<Column>) -> Self {
    Self::new(key, label, Kind::Rows(columns))
  }

  #[must_use]
  pub fn hint(mut self, hint: &'static str) -> Self {
    self.hint = hint;
    self
  }

  #[must_use]
  pub fn like(mut self, placeholder: &'static str) -> Self {
    self.placeholder = placeholder;
    self
  }

  #[must_use]
  pub fn value(mut self, value: impl Into<String>) -> Self {
    self.value = value.into();
    self
  }

  /// What the rows start with, where they take text.
  #[must_use]
  pub fn starting_with(mut self, rows: Vec<Vec<String>>) -> Self {
    self.rows = rows;
    self
  }

  /// Leave the field out unless `option` of the choice `key` is chosen.
  #[must_use]
  pub fn only_with(mut self, key: &'static str, option: &'static str) -> Self {
    self.only_with = Some((key, option));
    self
  }

  /// Offered beside the field, which takes anything else too.
  #[must_use]
  pub fn suggest(mut self, suggestions: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
    self.suggestions = suggestions.into_iter().map(Into::into).collect();
    self
  }
}

type Group = (&'static str, Vec<Field>);

/// Fields under headings. More than one page are shown as tabs.
pub struct Page {
  title: &'static str,
  groups: Vec<Group>,
}

impl Page {
  pub fn new(title: &'static str, groups: Vec<Group>) -> Self {
    Self { title, groups }
  }
}

enum CellState {
  Text(Entity<InputState>),
  Long(Entity<TextareaState>),
  Choice(usize),
  Switch(bool),
}

enum State {
  Text(Entity<InputState>),
  Long(Entity<TextareaState>),
  Switch(bool),
  Choice(usize),
  Rows(Vec<Vec<CellState>>),
}

type OnChange = Rc<dyn Fn(&Values, &mut App)>;

/// Something shown under a form that follows what is filled in.
struct Note {
  view: AnyView,
  on_change: OnChange,
}

struct Form {
  note: Option<Note>,
  pages: Vec<Page>,
  page: usize,
  states: HashMap<&'static str, State>,
  errors: HashMap<&'static str, String>,
  typed: Vec<Subscription>,
}

fn is_empty(cell: &CellState, cx: &App) -> bool {
  match cell {
    CellState::Text(input) => input.read(cx).value().trim().is_empty(),
    CellState::Long(input) => input.read(cx).value().trim().is_empty(),
    CellState::Choice(_) | CellState::Switch(_) => true,
  }
}

impl Form {
  fn new(pages: Vec<Page>, note: Option<Note>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let mut form = Self {
      note,
      pages,
      page: 0,
      states: HashMap::new(),
      errors: HashMap::new(),
      typed: Vec::new(),
    };
    let fields: Vec<_> = form
      .fields()
      .map(|field| {
        let rows = field.rows.clone();
        (
          field.key,
          field.kind.clone(),
          field.placeholder,
          field.value.clone(),
          rows,
        )
      })
      .collect();
    for (key, kind, placeholder, value, filled) in fields {
      let state = match kind {
        Kind::Text | Kind::Secret | Kind::Folder => {
          let is_secret = matches!(kind, Kind::Secret);
          let input = cx.new(|cx| {
            InputState::new(window, cx)
              .placeholder(placeholder)
              .default_value(value)
              .masked(is_secret)
          });
          form.typed.push(cx.subscribe(&input, move |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
              this.errors.remove(key);
              this.changed(cx);
            }
          }));
          State::Text(input)
        }
        Kind::Long => {
          let input = cx.new(|cx| {
            TextareaState::new(window, cx)
              .auto_grow(3, 6)
              .placeholder(placeholder)
              .default_value(value)
          });
          form.typed.push(cx.subscribe(&input, move |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
              this.errors.remove(key);
              this.changed(cx);
            }
          }));
          State::Long(input)
        }
        Kind::Switch => State::Switch(!value.is_empty()),
        Kind::Choice(options) => State::Choice(options.iter().position(|option| *option == value).unwrap_or(0)),
        Kind::Rows(columns) => {
          let mut rows = Vec::new();
          for texts in filled {
            let row = form.new_row(key, &columns, window, cx);
            for (cell, text) in row.iter().zip(texts) {
              if let CellState::Text(input) = cell {
                input.update(cx, |input, cx| input.set_value(text, window, cx));
              }
            }
            rows.push(row);
          }
          rows.push(form.new_row(key, &columns, window, cx));
          State::Rows(rows)
        }
      };
      form.states.insert(key, state);
    }
    form
  }

  fn fields(&self) -> impl Iterator<Item = &Field> {
    let groups = self.pages.iter().flat_map(|page| &page.groups);
    groups.flat_map(|(_, fields)| fields)
  }

  /// Whether the choices made so far leave room for a field.
  fn is_there(&self, field: &Field) -> bool {
    let Some((key, wanted)) = field.only_with else {
      return true;
    };
    let choice = self.fields().find(|field| field.key == key);
    match (self.states.get(key), choice.map(|field| &field.kind)) {
      (Some(State::Choice(chosen)), Some(Kind::Choice(options))) => options.get(*chosen) == Some(&wanted),
      _ => false,
    }
  }

  fn new_row(
    &mut self,
    key: &'static str,
    columns: &[Column],
    window: &mut Window,
    cx: &mut Context<'_, Self>,
  ) -> Vec<CellState> {
    let cells = columns.iter().map(|column| match &column.cell {
      Cell::Text(placeholder) => {
        let placeholder = placeholder.clone();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        self
          .typed
          .push(cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
              this.on_row_typed(key, window, cx);
            }
          }));
        CellState::Text(input)
      }
      Cell::Long(placeholder) => {
        let placeholder = placeholder.clone();
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 8).placeholder(placeholder));
        self
          .typed
          .push(cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
              this.on_row_typed(key, window, cx);
            }
          }));
        CellState::Long(input)
      }
      Cell::Choice(_) => CellState::Choice(0),
      Cell::Switch(_) => CellState::Switch(false),
    });
    cells.collect()
  }

  /// Keep one empty row at the end.
  fn on_row_typed(&mut self, key: &'static str, window: &mut Window, cx: &mut Context<'_, Self>) {
    self.errors.remove(key);
    let is_full = match self.states.get(key) {
      Some(State::Rows(rows)) => rows.last().is_none_or(|row| row.iter().any(|cell| !is_empty(cell, cx))),
      _ => false,
    };
    let columns = self
      .fields()
      .find(|field| field.key == key)
      .map(|field| field.kind.clone());
    if let Some(Kind::Rows(columns)) = columns.filter(|_| is_full) {
      let row = self.new_row(key, &columns, window, cx);
      if let Some(State::Rows(rows)) = self.states.get_mut(key) {
        rows.push(row);
      }
    }
    cx.notify();
  }

  fn changed(&self, cx: &mut Context<'_, Self>) {
    if let Some(note) = &self.note {
      let on_change = Rc::clone(&note.on_change);
      let values = self.values(cx);
      on_change(&values, cx);
    }
    cx.notify();
  }

  fn values(&self, cx: &App) -> Values {
    let fields = self.fields().filter(|field| self.is_there(field)).filter_map(|field| {
      let value = match (self.states.get(field.key)?, &field.kind) {
        (State::Text(input), _) => Value::Text(input.read(cx).value().to_string()),
        (State::Long(input), _) => Value::Text(input.read(cx).value().to_string()),
        (State::Switch(is_on), _) => Value::Switch(*is_on),
        (State::Choice(ix), Kind::Choice(options)) => Value::Text((*options.get(*ix)?).to_string()),
        (State::Rows(rows), Kind::Rows(columns)) => {
          let rows = rows.iter().filter(|row| row.iter().any(|cell| !is_empty(cell, cx)));
          let text = |(cell, column): (&CellState, &Column)| match (cell, &column.cell) {
            (CellState::Text(input), _) => input.read(cx).value().trim().to_string(),
            (CellState::Long(input), _) => input.read(cx).value().to_string(),
            (CellState::Choice(ix), Cell::Choice(options)) => {
              options.get(*ix).map(|option| (*option).to_string()).unwrap_or_default()
            }
            (CellState::Switch(true), _) => "on".to_string(),
            _ => String::new(),
          };
          Value::Rows(rows.map(|row| row.iter().zip(columns).map(text).collect()).collect())
        }
        _ => return None,
      };
      Some((field.key, value))
    });
    fields.collect()
  }

  /// Show what is wrong, on the page where the first of it is.
  fn show_errors(&mut self, errors: Errors, cx: &mut Context<'_, Self>) {
    let page = errors.first().and_then(|(wrong, _)| {
      let has_it = |page: &Page| {
        page
          .groups
          .iter()
          .flat_map(|(_, fields)| fields)
          .any(|field| field.key == *wrong)
      };
      self.pages.iter().position(has_it)
    });
    if let Some(page) = page {
      self.page = page;
    }
    self.errors.clear();
    for (key, why) in errors {
      self.errors.entry(key).or_insert(why);
    }
    cx.notify();
  }

  fn focus_first(&self, window: &mut Window, cx: &mut App) {
    let first = self.fields().find_map(|field| match self.states.get(field.key) {
      Some(State::Text(input)) => Some(input.clone()),
      _ => None,
    });
    if let Some(first) = first {
      first.update(cx, |input, cx| input.focus(window, cx));
    }
  }

  fn render_field(&self, field: &Field, cx: &Context<'_, Self>) -> Div {
    let key = field.key;
    let error = self.errors.get(key).cloned();
    let error = error.map(|why| div().text_sm().text_color(cx.theme().danger).child(why));
    let control: AnyElement = match (self.states.get(key), &field.kind) {
      (Some(State::Text(input)), _) => {
        let mut control = Input::new(input).aria_label(field.label).small();
        if matches!(field.kind, Kind::Folder) {
          control = control.suffix(browse(key, input.clone()));
        } else if !field.suggestions.is_empty() {
          control = control.suffix(suggest(key, field.label, field.suggestions.clone(), input.clone()));
        }
        div().w(rems(19.)).child(control).into_any_element()
      }
      (Some(State::Switch(is_on)), _) => Switch::new(key)
        .accessibility_label(field.label)
        .checked(*is_on)
        .on_click(cx.listener(move |this, is_on: &bool, _, cx| {
          this.states.insert(key, State::Switch(*is_on));
          this.errors.remove(key);
          cx.notify();
        }))
        .into_any_element(),
      (Some(State::Choice(chosen)), Kind::Choice(options)) => TabBar::new(key)
        .segmented()
        .small()
        .selected_index(*chosen)
        .children(options.iter().map(|option| Tab::new().label(*option)))
        .on_click(cx.listener(move |this, ix: &usize, _, cx| {
          this.states.insert(key, State::Choice(*ix));
          cx.notify();
        }))
        .into_any_element(),
      (Some(State::Rows(rows)), Kind::Rows(columns)) => {
        let count = rows.len();
        let rows = rows
          .iter()
          .enumerate()
          .map(|(ix, row)| Self::render_row(field, columns, ix, row, ix + 1 == count, cx));
        return v_flex()
          .px_3()
          .py_2p5()
          .gap_2()
          .child(heading(field, cx))
          .children(rows)
          .children(error);
      }
      (Some(State::Long(input)), _) => {
        let control = Textarea::new(input).aria_label(field.label).small();
        return v_flex()
          .px_3()
          .py_2p5()
          .gap_2()
          .child(heading(field, cx))
          .child(control)
          .children(error);
      }
      _ => div().into_any_element(),
    };
    form_row(field.label, field.hint, control, cx).children(error)
  }

  fn render_row(
    field: &Field,
    columns: &[Column],
    ix: usize,
    row: &[CellState],
    is_last: bool,
    cx: &Context<'_, Self>,
  ) -> Div {
    let key = field.key;
    let name = |column: usize| SharedString::from(format!("{key}-{ix}-{column}"));
    let label = |what: &str| format!("{} {}: {what}", field.label, ix + 1);
    let cells = row.iter().zip(columns).enumerate().map(|(at, (cell, column))| {
      let width = |el: Div| el.flex_grow(column.share).flex_basis(rems(0.)).min_w_0();
      match (cell, &column.cell) {
        (CellState::Text(input), Cell::Text(what)) => {
          width(div()).child(Input::new(input).aria_label(label(what)).small())
        }
        (CellState::Long(input), Cell::Long(what)) => {
          width(div()).child(Textarea::new(input).aria_label(label(what)).small())
        }
        (CellState::Choice(chosen), Cell::Choice(options)) => div().flex_shrink_0().child(
          TabBar::new(name(at))
            .segmented()
            .small()
            .selected_index(*chosen)
            .children(options.iter().map(|option| Tab::new().label(*option)))
            .on_click(cx.listener(move |this, chosen: &usize, _, cx| {
              this.set_cell(key, ix, at, CellState::Choice(*chosen), cx);
            })),
        ),
        (CellState::Switch(is_on), Cell::Switch(what)) => div().flex_shrink_0().child(
          Switch::new(name(at))
            .label(*what)
            .small()
            .checked(*is_on)
            .on_click(cx.listener(move |this, is_on: &bool, _, cx| {
              this.set_cell(key, ix, at, CellState::Switch(*is_on), cx);
            })),
        ),
        _ => div(),
      }
    });
    let remove = Button::new(name(columns.len()))
      .icon(IconName::Close)
      .ghost()
      .small()
      .tooltip("Remove")
      .on_click(cx.listener(move |this, _, _, cx| {
        if let Some(State::Rows(rows)) = this.states.get_mut(key) {
          rows.remove(ix);
        }
        this.errors.remove(key);
        cx.notify();
      }));
    h_flex()
      .items_start()
      .gap_2()
      .children(cells)
      // The empty one at the end stays, but keeps the others in line.
      .child(div().when(is_last, Styled::invisible).child(remove))
  }

  fn set_cell(&mut self, key: &'static str, row: usize, column: usize, state: CellState, cx: &mut Context<'_, Self>) {
    if let Some(State::Rows(rows)) = self.states.get_mut(key)
      && let Some(cell) = rows.get_mut(row).and_then(|row| row.get_mut(column))
    {
      *cell = state;
    }
    self.errors.remove(key);
    cx.notify();
  }
}

/// Above a field that takes the whole width.
fn heading(field: &Field, cx: &App) -> Div {
  let muted = cx.theme().muted_foreground;
  v_flex()
    .child(div().text_sm().child(field.label))
    .when(!field.hint.is_empty(), |el| {
      el.child(div().text_xs().text_color(muted).child(field.hint))
    })
}

/// A button in the field that lists what is known already.
fn suggest(
  key: &'static str,
  label: &'static str,
  suggestions: Vec<SharedString>,
  input: Entity<InputState>,
) -> impl IntoElement {
  Button::new(SharedString::from(format!("suggest-{key}")))
    .icon(IconName::ChevronDown)
    .ghost()
    .xsmall()
    .tooltip(format!("Choose: {}", label.to_lowercase()))
    .dropdown_menu(move |menu, _, _| {
      suggestions.iter().fold(menu.scrollable(true), |menu, suggestion| {
        let (input, text) = (input.clone(), suggestion.clone());
        menu.item(PopupMenuItem::new(suggestion.clone()).on_click(move |_, window, cx| {
          input.update(cx, |input, cx| input.set_value(text.clone(), window, cx));
        }))
      })
    })
}

/// A button in the field that asks the system for a folder.
fn browse(key: &'static str, input: Entity<InputState>) -> impl IntoElement {
  Button::new(SharedString::from(format!("browse-{key}")))
    .icon(IconName::FolderOpen)
    .ghost()
    .xsmall()
    .tooltip("Choose a folder")
    .on_click(move |_, window, cx| {
      let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Choose".into()),
      });
      let (input, handle) = (input.clone(), window.window_handle());
      cx.spawn(async move |cx| {
        let Ok(Ok(Some(folders))) = chosen.await else {
          return;
        };
        if let Some(folder) = folders.first() {
          let folder = folder.display().to_string();
          let _ = handle.update(cx, |_, window, cx| {
            input.update(cx, |input, cx| input.set_value(folder, window, cx));
          });
        }
      })
      .detach();
    })
}

impl Render for Form {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let page = &self.pages[self.page];
    let groups = page.groups.iter().map(|(title, fields)| {
      let shown = fields.iter().filter(|field| self.is_there(field));
      let rows = shown.map(|field| self.render_field(field, cx));
      form_rows(title, rows.collect(), cx)
    });
    let note = self.note.as_ref().map(|note| note.view.clone());
    let content = v_flex().gap_5().children(groups);
    if self.pages.len() == 1 {
      let fields = div().id("form").max_h(rems(34.)).overflow_y_scrollbar().child(content);
      return v_flex().gap_4().child(fields).children(note).into_any_element();
    }
    let tabs = TabBar::new("form-pages")
      .underline()
      .selected_index(self.page)
      .children(self.pages.iter().map(|page| Tab::new().label(page.title)))
      .on_click(cx.listener(|this, ix: &usize, _, cx| {
        this.page = *ix;
        cx.notify();
      }));
    v_flex()
      .gap_4()
      .child(tabs)
      .child(div().id("form").h(rems(28.)).overflow_y_scrollbar().child(content))
      .children(note)
      .into_any_element()
  }
}

/// A dialog with a form in it.
pub struct FormDialog {
  title: SharedString,
  confirm: &'static str,
  other: Option<&'static str>,
  pages: Vec<Page>,
  note: Option<Note>,
}

impl FormDialog {
  pub fn new(title: impl Into<SharedString>, confirm: &'static str, pages: Vec<Page>) -> Self {
    Self {
      title: title.into(),
      confirm,
      other: None,
      pages,
      note: None,
    }
  }

  /// Show `view` under the form, and tell `on_change` what is filled in.
  #[must_use]
  pub fn note(mut self, view: impl Into<AnyView>, on_change: impl Fn(&Values, &mut App) + 'static) -> Self {
    self.note = Some(Note {
      view: view.into(),
      on_change: Rc::new(on_change),
    });
    self
  }

  /// A second thing to do with what was filled in.
  #[must_use]
  pub fn other(mut self, label: &'static str) -> Self {
    self.other = Some(label);
    self
  }

  /// `read` makes something of what was filled in, or says what is wrong with
  /// it, in which case the dialog stays. `submit` is told whether the other
  /// button was used.
  pub fn open<T: 'static>(
    self,
    read: fn(&mut Reader<'_>) -> T,
    submit: impl Fn(T, bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
  ) {
    let form = cx.new(|cx| Form::new(self.pages, self.note, window, cx));
    let submit = Rc::new(submit);
    let run = |is_other: bool| {
      let (form, submit) = (form.clone(), Rc::clone(&submit));
      move |window: &mut Window, cx: &mut App| {
        let values = form.read(cx).values(cx);
        let mut reader = Reader::new(&values);
        let value = read(&mut reader);
        match reader.finish(value) {
          Ok(value) => {
            window.close_dialog(cx);
            submit(value, is_other, window, cx);
          }
          Err(errors) => form.update(cx, |form, cx| form.show_errors(errors, cx)),
        }
      }
    };
    let mut shell = DialogShell::new(self.title)
      .width(680.)
      .confirm(self.confirm, run(false));
    if let Some(label) = self.other {
      shell = shell.other(label, run(true));
    }
    shell.show(form.clone(), window, cx);
    // The dialog takes the focus when it opens.
    window.defer(cx, move |window, cx| {
      let form = form.clone();
      form.update(cx, |form, cx| form.focus_first(window, cx));
    });
  }
}
