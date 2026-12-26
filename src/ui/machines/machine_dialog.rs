use dockside_core::colima::{
  ColimaConfig, KubernetesConfig, MountConfig, MountType, NetworkConfig, NetworkMode, PortForwarder, ProvisionMode,
  ProvisionScript, VmArch, VmRuntime, VmType,
};
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{
  ActiveTheme, IconName, Selectable, Sizable,
  button::{Button, ButtonVariants},
  h_flex, v_flex,
};
use gpui_kit::{
  App, Context, Div, Entity, PathPromptOptions, Render, SharedString, Subscription, Window, div, prelude::*, rems,
};

use crate::assets::AppIcon;
use crate::state::settings_state;
use crate::ui::components::{choice_field, form_field, switch_field, text_field};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
  General,
  Virtualization,
  Files,
  Network,
  Kubernetes,
  Docker,
  Environment,
  Scripts,
}

const PAGES: [(Page, &str); 8] = [
  (Page::General, "General"),
  (Page::Virtualization, "Virtualization"),
  (Page::Files, "Files and disks"),
  (Page::Network, "Network"),
  (Page::Kubernetes, "Kubernetes"),
  (Page::Docker, "Docker engine"),
  (Page::Environment, "Environment"),
  (Page::Scripts, "Scripts"),
];

const RUNTIMES: [(VmRuntime, &str); 4] = [
  (VmRuntime::Docker, "Docker"),
  (VmRuntime::Containerd, "containerd"),
  (VmRuntime::Incus, "Incus"),
  (VmRuntime::None, "Nothing"),
];
const ARCHITECTURES: [(VmArch, &str); 3] = [
  (VmArch::Host, "Same as this computer"),
  (VmArch::Aarch64, "ARM"),
  (VmArch::X86_64, "Intel"),
];
const NETWORK_MODES: [(NetworkMode, &str); 2] = [(NetworkMode::Shared, "Shared"), (NetworkMode::Bridged, "Bridged")];
const PORT_FORWARDERS: [(PortForwarder, &str); 3] = [
  (PortForwarder::Ssh, "SSH"),
  (PortForwarder::Grpc, "gRPC"),
  (PortForwarder::None, "Off"),
];
const SCRIPT_MODES: [(ProvisionMode, &str); 4] = [
  (ProvisionMode::System, "As root"),
  (ProvisionMode::User, "As you"),
  (ProvisionMode::AfterBoot, "Before containers"),
  (ProvisionMode::Ready, "After containers"),
];

/// A list the user adds to, each entry made of one or two parts.
struct Entries {
  parts: Vec<(&'static str, Entity<InputState>)>,
  /// Put between the parts of an entry.
  joiner: &'static str,
  added: Vec<Vec<String>>,
}

impl Entries {
  fn new(
    parts: &[(&'static str, &'static str)],
    joiner: &'static str,
    added: Vec<Vec<String>>,
    window: &mut Window,
    cx: &mut App,
  ) -> Self {
    Self {
      parts: parts
        .iter()
        .map(|(label, example)| {
          let input = cx.new(|cx| InputState::new(window, cx).placeholder(*example));
          (*label, input)
        })
        .collect(),
      joiner,
      added,
    }
  }

  fn typed(&self, cx: &App) -> Option<Vec<String>> {
    let typed: Vec<String> = self
      .parts
      .iter()
      .map(|(_, input)| input.read(cx).value().trim().to_string())
      .collect();
    typed.first().is_some_and(|first| !first.is_empty()).then_some(typed)
  }

  /// Everything added, and what was typed but not added yet: whoever fills in
  /// a field and saves means it.
  fn all(&self, cx: &App) -> Vec<Vec<String>> {
    self.added.iter().cloned().chain(self.typed(cx)).collect()
  }

  fn values(&self, cx: &App) -> Vec<String> {
    self.all(cx).into_iter().map(|mut entry| entry.remove(0)).collect()
  }

  fn pairs<C: FromIterator<(String, String)>>(&self, cx: &App) -> C {
    let pair = |mut entry: Vec<String>| {
      let value = entry.pop().unwrap_or_default();
      (entry.pop().unwrap_or_default(), value)
    };
    self.all(cx).into_iter().map(pair).collect()
  }

  fn add_typed(&mut self, window: &mut Window, cx: &mut App) {
    if let Some(entry) = self.typed(cx) {
      self.added.push(entry);
      for (_, input) in &self.parts {
        input.update(cx, |input, cx| input.set_value("", window, cx));
      }
      if let Some((_, first)) = self.parts.first() {
        first.update(cx, |input, cx| input.focus(window, cx));
      }
    }
  }
}

/// Which list of the dialog something is about.
type EntriesOf = fn(&mut MachineDialog) -> &mut Entries;

struct Mount {
  location: String,
  writable: bool,
}

struct Script {
  mode: ProvisionMode,
  text: Entity<EditorState>,
}

/// Every setting of a Colima machine that isn't written by hand in its file.
pub struct MachineDialog {
  /// The machine being edited, or `None` for a new one.
  editing: Option<String>,
  /// What it is set to now. What has no field here is kept.
  now: ColimaConfig,
  page: Page,

  name: Entity<InputState>,
  cpus: Entity<InputState>,
  memory: Entity<InputState>,
  disk: Entity<InputState>,
  hostname: Entity<InputState>,
  runtime: VmRuntime,
  auto_activate: bool,

  vm_type: VmType,
  arch: VmArch,
  rosetta: bool,
  nested_virtualization: bool,
  binfmt: bool,
  cpu_type: Entity<InputState>,

  mounts: Vec<Mount>,
  mount_type: MountType,
  mount_inotify: bool,
  root_disk: Entity<InputState>,
  disk_image: Entity<InputState>,

  network_mode: NetworkMode,
  interface: Entity<InputState>,
  address: bool,
  preferred_route: bool,
  host_addresses: bool,
  port_forwarder: PortForwarder,
  dns: Entries,
  dns_hosts: Entries,
  ssh_agent: bool,
  ssh_config: bool,
  ssh_port: Entity<InputState>,

  kubernetes: bool,
  kubernetes_version: Entity<InputState>,
  k3s_args: Entity<InputState>,
  kubernetes_port: Entity<InputState>,

  buildkit: bool,
  insecure_registries: Entries,
  registry_mirrors: Entries,

  environment: Entries,
  scripts: Vec<Script>,
  _entered: Vec<Subscription>,
}

impl MachineDialog {
  pub fn new_create(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let settings = &settings_state(cx).read(cx).settings;
    let config = ColimaConfig {
      cpu: settings.colima_default_cpus,
      memory: f64::from(settings.colima_default_memory_gb),
      disk: settings.colima_default_disk_gb,
      ..ColimaConfig::for_new_machine()
    };
    Self::new(None, config, window, cx)
  }

  pub fn new_edit(name: String, config: ColimaConfig, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    Self::new(Some(name), config, window, cx)
  }

  fn new(editing: Option<String>, now: ColimaConfig, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
    let mut input = |example: &'static str, value: String| {
      cx.new(|cx| InputState::new(window, cx).placeholder(example).default_value(value))
    };
    let name = input("work", editing.clone().unwrap_or_default());
    let cpus = input("", now.cpu.to_string());
    let memory = input("", now.memory.to_string());
    let disk = input("", now.disk.to_string());
    let hostname = input("colima", now.hostname.clone());
    let cpu_type = input("host", now.cpu_type.clone());
    let root_disk = input("", now.root_disk.to_string());
    let disk_image = input("Downloaded by Colima", now.disk_image.clone());
    let interface = input("en0", now.network.interface.clone());
    let ssh_port = input("0", now.ssh_port.to_string());
    let kubernetes_version = input("Latest stable", now.kubernetes.version.clone());
    let k3s_args = input("", now.kubernetes.k3s_args.join(" "));
    let kubernetes_port = input("0", now.kubernetes.port.to_string());

    let single = |values: &[String]| values.iter().map(|value| vec![value.clone()]).collect();
    let pairs = |map: &std::collections::HashMap<String, String>| {
      let mut pairs: Vec<Vec<String>> = map.iter().map(|(k, v)| vec![k.clone(), v.clone()]).collect();
      pairs.sort();
      pairs
    };
    let docker = |key: &str| -> Vec<Vec<String>> {
      let values = now.docker[key].as_array().into_iter().flatten();
      values
        .filter_map(|value| value.as_str().map(|value| vec![value.to_string()]))
        .collect()
    };
    let dns = Entries::new(&[("DNS server", "8.8.8.8")], "", single(&now.network.dns), window, cx);
    let dns_hosts = Entries::new(
      &[("Host name", "db.example.com"), ("Address or host", "192.168.5.2")],
      " → ",
      pairs(&now.network.dns_hosts),
      window,
      cx,
    );
    let environment = Entries::new(
      &[("Name", "NAME"), ("Value", "value")],
      "=",
      pairs(&now.env),
      window,
      cx,
    );
    let insecure_registries = Entries::new(
      &[("Insecure registry", "registry.example.com:5000")],
      "",
      docker("insecure-registries"),
      window,
      cx,
    );
    let registry_mirrors = Entries::new(
      &[("Registry mirror", "https://mirror.example.com")],
      "",
      docker("registry-mirrors"),
      window,
      cx,
    );
    let mut entered = Vec::new();
    let lists: [(&Entries, EntriesOf); 5] = [
      (&dns, |this| &mut this.dns),
      (&dns_hosts, |this| &mut this.dns_hosts),
      (&environment, |this| &mut this.environment),
      (&insecure_registries, |this| &mut this.insecure_registries),
      (&registry_mirrors, |this| &mut this.registry_mirrors),
    ];
    for (entries, list) in lists {
      for (_, input) in &entries.parts {
        entered.push(cx.subscribe_in(input, window, move |this, _, event, window, cx| {
          if matches!(event, InputEvent::PressEnter { .. }) {
            list(this).add_typed(window, cx);
            cx.notify();
          }
        }));
      }
    }
    let scripts = now
      .provision
      .iter()
      .map(|script| Script {
        mode: script.mode,
        text: script_editor(&script.script, window, cx),
      })
      .collect();

    Self {
      editing,
      page: Page::General,
      name,
      cpus,
      memory,
      disk,
      hostname,
      runtime: now.runtime,
      auto_activate: now.auto_activate,
      vm_type: now.vm_type,
      arch: now.arch,
      rosetta: now.rosetta,
      nested_virtualization: now.nested_virtualization,
      binfmt: now.binfmt,
      cpu_type,
      mounts: now
        .mounts
        .iter()
        .map(|mount| Mount {
          location: mount.location.clone(),
          writable: mount.writable,
        })
        .collect(),
      mount_type: now.mount_type,
      mount_inotify: now.mount_inotify,
      root_disk,
      disk_image,
      network_mode: now.network.mode,
      interface,
      address: now.network.address,
      preferred_route: now.network.preferred_route,
      host_addresses: now.network.host_addresses,
      port_forwarder: now.port_forwarder,
      dns,
      dns_hosts,
      ssh_agent: now.forward_agent,
      ssh_config: now.ssh_config,
      ssh_port,
      kubernetes: now.kubernetes.enabled,
      kubernetes_version,
      k3s_args,
      kubernetes_port,
      buildkit: now.docker["features"]["buildkit"].as_bool().unwrap_or(true),
      insecure_registries,
      registry_mirrors,
      environment,
      scripts,
      now,
      _entered: entered,
    }
  }

  pub fn name(&self, cx: &App) -> String {
    self
      .editing
      .clone()
      .unwrap_or_else(|| self.name.read(cx).value().trim().to_string())
  }

  pub fn config(&self, cx: &App) -> ColimaConfig {
    let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
    // A number that isn't one leaves the setting as it is.
    let number = |input: &Entity<InputState>, now: u32| text(input).parse().unwrap_or(now);
    let now = &self.now;
    ColimaConfig {
      cpu: number(&self.cpus, now.cpu),
      disk: number(&self.disk, now.disk),
      memory: text(&self.memory).parse().unwrap_or(now.memory),
      arch: self.arch,
      runtime: self.runtime,
      hostname: text(&self.hostname),
      kubernetes: KubernetesConfig {
        enabled: self.kubernetes,
        version: text(&self.kubernetes_version),
        k3s_args: text(&self.k3s_args).split_whitespace().map(String::from).collect(),
        port: number(&self.kubernetes_port, now.kubernetes.port),
      },
      auto_activate: self.auto_activate,
      network: NetworkConfig {
        address: self.address,
        mode: self.network_mode,
        interface: text(&self.interface),
        preferred_route: self.preferred_route,
        dns: self.dns.values(cx),
        dns_hosts: self.dns_hosts.pairs(cx),
        host_addresses: self.host_addresses,
      },
      forward_agent: self.ssh_agent,
      docker: self.docker_config(cx),
      vm_type: self.vm_type,
      port_forwarder: self.port_forwarder,
      rosetta: self.rosetta,
      binfmt: self.binfmt,
      nested_virtualization: self.nested_virtualization,
      mount_type: self.mount_type,
      mount_inotify: self.mount_inotify,
      cpu_type: text(&self.cpu_type),
      provision: self
        .scripts
        .iter()
        .map(|script| ProvisionScript {
          mode: script.mode,
          script: script.text.read(cx).text().to_string(),
        })
        .filter(|script| !script.script.trim().is_empty())
        .collect(),
      ssh_config: self.ssh_config,
      ssh_port: number(&self.ssh_port, now.ssh_port),
      mounts: self
        .mounts
        .iter()
        .map(|mount| MountConfig::new(&mount.location, mount.writable))
        .collect(),
      disk_image: text(&self.disk_image),
      root_disk: number(&self.root_disk, now.root_disk),
      env: self.environment.pairs(cx),
    }
  }

  /// The engine's settings, including those without a field here.
  fn docker_config(&self, cx: &App) -> serde_json::Value {
    let mut docker = self.now.docker.as_object().cloned().unwrap_or_default();
    let buildkit = &self.now.docker["features"]["buildkit"];
    if buildkit.as_bool().unwrap_or(true) != self.buildkit {
      let features = docker.entry("features").or_insert_with(|| serde_json::json!({}));
      features["buildkit"] = self.buildkit.into();
    }
    for (key, entries) in [
      ("insecure-registries", &self.insecure_registries),
      ("registry-mirrors", &self.registry_mirrors),
    ] {
      let values = entries.values(cx);
      if values.is_empty() {
        docker.remove(key);
      } else {
        docker.insert(key.to_string(), values.into());
      }
    }
    docker.into()
  }

  fn switch(
    label: &'static str,
    hint: &'static str,
    checked: bool,
    cx: &Context<'_, Self>,
    set: fn(&mut Self, bool),
  ) -> Div {
    let form = cx.weak_entity();
    switch_field(label, checked, Some(hint), cx, move |checked, _, cx| {
      form
        .update(cx, |form, cx| {
          set(form, checked);
          cx.notify();
        })
        .ok();
    })
  }

  /// One of a few options.
  fn choice<T: Copy + PartialEq + 'static>(
    label: &'static str,
    hint: Option<&'static str>,
    options: Vec<(T, &'static str)>,
    selected: T,
    cx: &Context<'_, Self>,
    set: fn(&mut Self, T),
  ) -> Div {
    let ix = options.iter().position(|(option, _)| *option == selected);
    let labels: Vec<&'static str> = options.iter().map(|(_, label)| *label).collect();
    let form = cx.weak_entity();
    choice_field(label, &labels, ix.unwrap_or(usize::MAX), hint, cx, move |ix, _, cx| {
      form
        .update(cx, |form, cx| {
          set(form, options[ix].0);
          cx.notify();
        })
        .ok();
    })
  }

  /// A [`choice`](Self::choice) that Colima only listens to for a new
  /// machine.
  fn choice_for_new<T: Copy + PartialEq + 'static>(
    &self,
    label: &'static str,
    hint: Option<&'static str>,
    options: Vec<(T, &'static str)>,
    selected: T,
    cx: &Context<'_, Self>,
    set: fn(&mut Self, T),
  ) -> Div {
    if self.editing.is_none() {
      return Self::choice(label, hint, options, selected, cx, set);
    }
    let name = options.iter().find(|(option, _)| *option == selected);
    let name = name.map_or("", |(_, label)| *label);
    let fixed = Some("Can't be changed once the machine exists.");
    form_field(label, div().text_sm().child(name), fixed, cx)
  }

  fn list(
    title: &'static str,
    hint: &'static str,
    entries: &Entries,
    cx: &mut Context<'_, Self>,
    of: EntriesOf,
  ) -> Div {
    let theme = cx.theme();
    let (border, radius, mono) = (theme.border, theme.radius, theme.mono_font_family.clone());
    let rows = entries.added.iter().enumerate().map(|(ix, entry)| {
      let label = entry.join(entries.joiner);
      h_flex()
        .gap_2()
        .pl_3()
        .pr_1()
        .py_1()
        .border_1()
        .border_color(border)
        .rounded(radius)
        .child(
          div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_sm()
            .font_family(mono.clone())
            .child(label.clone()),
        )
        .child(
          Button::new(SharedString::from(format!("{title}-remove-{ix}")))
            .icon(IconName::Close)
            .ghost()
            .xsmall()
            .tooltip(format!("Remove {label}"))
            .on_click(cx.listener(move |this, _, _, cx| {
              of(this).added.remove(ix);
              cx.notify();
            })),
        )
    });
    let rows: Vec<Div> = rows.collect();
    let inputs = entries
      .parts
      .iter()
      .map(|(label, input)| div().flex_1().child(Input::new(input).aria_label(*label).w_full()));
    let add = h_flex().gap_2().children(inputs).child(
      Button::new(SharedString::from(format!("{title}-add")))
        .label("Add")
        .outline()
        .on_click(cx.listener(move |this, _, window, cx| {
          of(this).add_typed(window, cx);
          cx.notify();
        })),
    );
    form_field(title, v_flex().gap_2().children(rows).child(add), Some(hint), cx)
  }

  fn general(&self, cx: &mut Context<'_, Self>) -> Div {
    let is_new = self.editing.is_none();
    v_flex()
      .gap_5()
      .when(is_new, |el| {
        el.child(text_field(
          "Name",
          &self.name,
          Some("Letters, digits and dashes. “default” is what colima uses when a command names no profile."),
          cx,
        ))
      })
      .child(
        h_flex()
          .items_start()
          .gap_3()
          .child(text_field("CPUs", &self.cpus, None, cx).flex_1())
          .child(text_field("Memory in GiB", &self.memory, None, cx).flex_1())
          .child(text_field("Disk in GiB", &self.disk, (!is_new).then_some("Can only grow."), cx).flex_1()),
      )
      .child(self.choice_for_new(
        "Runs",
        Some("Dockside manages containers of Docker. The others are for their own tools."),
        RUNTIMES.to_vec(),
        self.runtime,
        cx,
        |this, runtime| this.runtime = runtime,
      ))
      .child(Self::switch(
        "Use it in docker and kubectl",
        "Every terminal switches to this machine whenever it starts.",
        self.auto_activate,
        cx,
        |this, checked| this.auto_activate = checked,
      ))
      .child(text_field("Host name", &self.hostname, None, cx))
  }

  fn virtualization(&self, cx: &mut Context<'_, Self>) -> Div {
    let is_vz = self.vm_type == VmType::Vz;
    let mut types = vec![(VmType::Qemu, "QEMU")];
    if cfg!(target_os = "macos") {
      types.insert(0, (VmType::Vz, "Apple"));
      if cfg!(target_arch = "aarch64") {
        types.push((VmType::Krunkit, "Krunkit"));
      }
    }
    let hint = match self.vm_type {
      VmType::Vz => "Apple's own is the fastest, from macOS 13 on.",
      VmType::Qemu => "QEMU works everywhere and can run any architecture.",
      VmType::Krunkit if dockside_core::process::find_binary("krunkit").is_none() => {
        "Krunkit gives AI models the graphics processor. It isn't installed: brew install slp/krunkit/krunkit"
      }
      VmType::Krunkit => "Krunkit gives AI models the graphics processor.",
    };
    v_flex()
      .gap_5()
      .child(self.choice_for_new(
        "Virtualization",
        Some(hint),
        types,
        self.vm_type,
        cx,
        |this, vm_type| {
          this.vm_type = vm_type;
          if vm_type != VmType::Vz {
            this.rosetta = false;
            this.nested_virtualization = false;
          }
          this.mount_type = match vm_type {
            VmType::Qemu => MountType::NineP,
            VmType::Vz | VmType::Krunkit => MountType::Virtiofs,
          };
        },
      ))
      .child(self.choice_for_new(
        "Architecture",
        None,
        ARCHITECTURES.to_vec(),
        self.arch,
        cx,
        |this, arch| this.arch = arch,
      ))
      .when(is_vz, |el| {
        el.child(Self::switch(
          "Rosetta",
          "Runs Intel images much faster on Apple silicon.",
          self.rosetta,
          cx,
          |this, checked| this.rosetta = checked,
        ))
        .child(Self::switch(
          "Nested virtualization",
          "Allows virtual machines inside this one. Needs an M3 or newer.",
          self.nested_virtualization,
          cx,
          |this, checked| this.nested_virtualization = checked,
        ))
      })
      .child(Self::switch(
        "Run images for other architectures",
        "Translates them as they run, which is slow without Rosetta.",
        self.binfmt,
        cx,
        |this, checked| this.binfmt = checked,
      ))
      .when(self.vm_type == VmType::Qemu, |el| {
        el.child(text_field(
          "CPU type",
          &self.cpu_type,
          Some("As in “qemu-system-aarch64 -cpu help”."),
          cx,
        ))
      })
  }

  fn choose_folder(cx: &mut Context<'_, Self>) {
    let folders = cx.prompt_for_paths(PathPromptOptions {
      files: false,
      directories: true,
      multiple: true,
      prompt: Some("Share".into()),
    });
    cx.spawn(async move |this, cx| {
      if let Ok(Ok(Some(folders))) = folders.await {
        this
          .update(cx, |this, cx| {
            this.mounts.extend(folders.into_iter().map(|folder| Mount {
              location: folder.display().to_string(),
              writable: true,
            }));
            cx.notify();
          })
          .ok();
      }
    })
    .detach();
  }

  fn files(&self, cx: &mut Context<'_, Self>) -> Div {
    let theme = cx.theme();
    let (border, radius) = (theme.border, theme.radius);
    let mounts: Vec<Div> = self
      .mounts
      .iter()
      .enumerate()
      .map(|(ix, mount)| {
        let access = if mount.writable { "Writable" } else { "Read-only" };
        h_flex()
          .gap_2()
          .pl_3()
          .pr_1()
          .py_1()
          .border_1()
          .border_color(border)
          .rounded(radius)
          .text_sm()
          .child(div().flex_1().min_w_0().truncate().child(mount.location.clone()))
          .child(
            Button::new(("mount-access", ix))
              .label(access)
              .ghost()
              .xsmall()
              .tooltip("Change whether containers can write to it")
              .on_click(cx.listener(move |this, _, _, cx| {
                this.mounts[ix].writable = !this.mounts[ix].writable;
                cx.notify();
              })),
          )
          .child(
            Button::new(("mount-remove", ix))
              .icon(IconName::Close)
              .ghost()
              .xsmall()
              .tooltip(format!("Stop sharing {}", mount.location))
              .on_click(cx.listener(move |this, _, _, cx| {
                this.mounts.remove(ix);
                cx.notify();
              })),
          )
      })
      .collect();
    let choose = h_flex().child(
      Button::new("mount-add")
        .label("Share a folder…")
        .icon(AppIcon::Plus)
        .outline()
        .small()
        .on_click(cx.listener(|_, _, _, cx| Self::choose_folder(cx))),
    );
    let mut kinds = vec![(MountType::Sshfs, "SSHFS"), (MountType::NineP, "9P")];
    if self.vm_type != VmType::Qemu {
      kinds.insert(0, (MountType::Virtiofs, "VirtioFS"));
    }
    v_flex()
      .gap_5()
      .child(form_field(
        "Shared folders",
        v_flex().gap_2().children(mounts).child(choose),
        Some("Only what is in these folders can be mounted into containers. Without any, it is your home folder."),
        cx,
      ))
      .child(self.choice_for_new(
        "Shared through",
        Some("VirtioFS is the fastest. For QEMU, 9P is the most reliable."),
        kinds,
        self.mount_type,
        cx,
        |this, kind| this.mount_type = kind,
      ))
      .child(Self::switch(
        "Pass on file changes",
        "Lets tools in containers notice edits you make here. Experimental.",
        self.mount_inotify,
        cx,
        |this, checked| this.mount_inotify = checked,
      ))
      .child(text_field(
        "System disk in GiB",
        &self.root_disk,
        Some("Holds the machine's own system, apart from containers and images."),
        cx,
      ))
      .child(text_field("Disk image", &self.disk_image, None, cx))
  }

  fn network(&self, cx: &mut Context<'_, Self>) -> Div {
    v_flex()
      .gap_5()
      .when(cfg!(target_os = "macos"), |el| {
        el.child(Self::switch(
          "Own address",
          "Makes the machine reachable at an address of its own.",
          self.address,
          cx,
          |this, checked| this.address = checked,
        ))
        .when(self.address, |el| {
          el.child(Self::switch(
            "Prefer it for outgoing connections",
            "Routes the machine's traffic through that address.",
            self.preferred_route,
            cx,
            |this, checked| this.preferred_route = checked,
          ))
        })
        .child(Self::choice(
          "Network",
          Some("Bridged puts the machine on the same network as this computer."),
          NETWORK_MODES.to_vec(),
          self.network_mode,
          cx,
          |this, mode| this.network_mode = mode,
        ))
        .when(self.network_mode == NetworkMode::Bridged, |el| {
          el.child(text_field("Interface", &self.interface, None, cx))
        })
      })
      .child(Self::choice(
        "Forward published ports through",
        Some("gRPC also forwards UDP, but is experimental."),
        PORT_FORWARDERS.to_vec(),
        self.port_forwarder,
        cx,
        |this, forwarder| this.port_forwarder = forwarder,
      ))
      .child(Self::switch(
        "Know this computer's addresses",
        "Allows publishing a port on only one of them.",
        self.host_addresses,
        cx,
        |this, checked| this.host_addresses = checked,
      ))
      .child(Self::list(
        "DNS servers",
        "Asked instead of this computer's.",
        &self.dns,
        cx,
        |this| &mut this.dns,
      ))
      .child(Self::list(
        "Host names",
        "Names that lead somewhere of your choice. They have no effect with DNS servers of your own.",
        &self.dns_hosts,
        cx,
        |this| &mut this.dns_hosts,
      ))
      .child(Self::switch(
        "Add it to your SSH settings",
        "Writes an entry to ~/.ssh/config, which editors need to connect.",
        self.ssh_config,
        cx,
        |this, checked| this.ssh_config = checked,
      ))
      .child(Self::switch(
        "Share your SSH agent",
        "Lets the machine use your SSH keys without copying them.",
        self.ssh_agent,
        cx,
        |this, checked| this.ssh_agent = checked,
      ))
      .child(text_field(
        "SSH port",
        &self.ssh_port,
        Some("0 picks one that is free."),
        cx,
      ))
  }

  fn cluster(&self, cx: &mut Context<'_, Self>) -> Div {
    v_flex()
      .gap_5()
      .child(Self::switch(
        "Run Kubernetes",
        "A small cluster of one node, made with k3s.",
        self.kubernetes,
        cx,
        |this, checked| this.kubernetes = checked,
      ))
      .when(self.kubernetes, |el| {
        el.child(text_field(
          "Version",
          &self.kubernetes_version,
          Some("Such as v1.35.0+k3s1."),
          cx,
        ))
        .child(text_field("k3s arguments", &self.k3s_args, None, cx))
        .child(text_field(
          "Port",
          &self.kubernetes_port,
          Some("Where kubectl reaches it. 0 picks one that is free."),
          cx,
        ))
      })
  }

  fn engine(&self, cx: &mut Context<'_, Self>) -> Div {
    if self.runtime != VmRuntime::Docker {
      return div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child("Only machines that run Docker have these settings.");
    }
    v_flex()
      .gap_5()
      .child(Self::switch(
        "BuildKit",
        "The current way to build images. Turn it off only for builds that need the old one.",
        self.buildkit,
        cx,
        |this, checked| this.buildkit = checked,
      ))
      .child(Self::list(
        "Registry mirrors",
        "Asked before Docker Hub.",
        &self.registry_mirrors,
        cx,
        |this| &mut this.registry_mirrors,
      ))
      .child(Self::list(
        "Insecure registries",
        "Used without checking who they are.",
        &self.insecure_registries,
        cx,
        |this| &mut this.insecure_registries,
      ))
  }

  fn provisioning(&self, cx: &mut Context<'_, Self>) -> Div {
    let theme = cx.theme();
    let (border, radius) = (theme.border, theme.radius);
    let scripts: Vec<Div> = self
      .scripts
      .iter()
      .enumerate()
      .map(|(ix, script)| {
        let modes = h_flex()
          .flex_1()
          .gap_1()
          .children(SCRIPT_MODES.iter().map(|(mode, label)| {
            let mode = *mode;
            Button::new(SharedString::from(format!("script-{ix}-{label}")))
              .label(*label)
              .ghost()
              .xsmall()
              .selected(script.mode == mode)
              .on_click(cx.listener(move |this, _, _, cx| {
                this.scripts[ix].mode = mode;
                cx.notify();
              }))
          }));
        v_flex()
          .border_1()
          .border_color(border)
          .rounded(radius)
          .overflow_hidden()
          .child(
            h_flex().p_1().border_b_1().border_color(border).child(modes).child(
              Button::new(("script-remove", ix))
                .icon(IconName::Close)
                .ghost()
                .xsmall()
                .tooltip("Remove this script")
                .on_click(cx.listener(move |this, _, _, cx| {
                  this.scripts.remove(ix);
                  cx.notify();
                })),
            ),
          )
          .child(
            div()
              .h(rems(8.))
              .child(Editor::new(&script.text).size_full().appearance(false)),
          )
      })
      .collect();
    v_flex()
      .gap_4()
      .child(
        div()
          .text_sm()
          .text_color(theme.muted_foreground)
          .child("Run every time the machine starts, so they must work when their job is already done."),
      )
      .children(scripts)
      .child(
        h_flex().child(
          Button::new("script-add")
            .label("Add script")
            .icon(AppIcon::Plus)
            .outline()
            .small()
            .on_click(cx.listener(|this, _, window, cx| {
              this.scripts.push(Script {
                mode: ProvisionMode::default(),
                text: script_editor("", window, cx),
              });
              cx.notify();
            })),
        ),
      )
  }
}

fn script_editor(text: &str, window: &mut Window, cx: &mut App) -> Entity<EditorState> {
  cx.new(|cx| {
    crate::ui::components::code_editor("bash", window, cx)
      .placeholder("apt-get install -y jq")
      .default_value(text.to_string())
  })
}

impl Render for MachineDialog {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
    let page = match self.page {
      Page::General => self.general(cx),
      Page::Virtualization => self.virtualization(cx),
      Page::Files => self.files(cx),
      Page::Network => self.network(cx),
      Page::Kubernetes => self.cluster(cx),
      Page::Docker => self.engine(cx),
      Page::Environment => Self::list(
        "Environment variables",
        "Set for everything in the machine, though not inside containers.",
        &self.environment,
        cx,
        |this| &mut this.environment,
      ),
      Page::Scripts => self.provisioning(cx),
    };
    let pages = PAGES.iter().map(|(page, label)| {
      let page = *page;
      Button::new(*label)
        .ghost()
        .small()
        .accessibility_label(*label)
        .child(div().w(rems(8.)).child(*label))
        .selected(self.page == page)
        .on_click(cx.listener(move |this, _, _, cx| {
          this.page = page;
          cx.notify();
        }))
    });
    h_flex()
      .items_stretch()
      .gap_4()
      .h(rems(28.))
      .child(v_flex().w(rems(9.)).flex_shrink_0().gap_1().children(pages))
      .child(
        div()
          .id(SharedString::from(format!("page-{:?}", self.page)))
          .flex_1()
          .min_w_0()
          .h_full()
          .overflow_y_scrollbar()
          // Leaves room for the ring around a focused field.
          .child(div().p_1().pr_4().child(page)),
      )
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn dialog(
    config: ColimaConfig,
    cx: &mut gpui_kit::TestAppContext,
    act: impl FnOnce(&mut MachineDialog, &mut Window, &mut Context<'_, MachineDialog>),
  ) -> ColimaConfig {
    cx.update(gpui_kit::init);
    let window = cx.add_window(|window, cx| MachineDialog::new_edit("work".into(), config, window, cx));
    window
      .update(cx, |dialog, window, cx| {
        act(dialog, window, cx);
        dialog.config(cx)
      })
      .unwrap()
  }

  #[gpui_kit::test]
  fn saving_without_a_change_changes_nothing(cx: &mut gpui_kit::TestAppContext) {
    let config = ColimaConfig {
      cpu: 6,
      memory: 4.5,
      mounts: vec![MountConfig::new("/srv", true)],
      env: [
        ("KEY".to_string(), "value".to_string()),
        ("EMPTY".to_string(), String::new()),
      ]
      .into(),
      provision: vec![ProvisionScript {
        mode: ProvisionMode::Ready,
        script: "true".into(),
      }],
      docker: serde_json::json!({
        "data-root": "/data",
        "features": { "buildkit": true, "other": true },
        "registry-mirrors": ["https://mirror.example.com"],
      }),
      ..ColimaConfig::default()
    };
    let before = serde_json::to_value(&config).unwrap();
    let after = dialog(config, cx, |_, _, _| {});
    assert_eq!(serde_json::to_value(after).unwrap(), before);
  }

  #[gpui_kit::test]
  fn what_was_typed_counts_without_being_added(cx: &mut gpui_kit::TestAppContext) {
    let config = dialog(ColimaConfig::default(), cx, |dialog, window, cx| {
      let type_into = |entries: &Entries, values: &[&str], window: &mut Window, cx: &mut App| {
        for ((_, input), value) in entries.parts.iter().zip(values) {
          input.update(cx, |input, cx| input.set_value(value.to_string(), window, cx));
        }
      };
      type_into(&dialog.environment, &["A", "1"], window, cx);
      dialog.environment.add_typed(window, cx);
      type_into(&dialog.environment, &["B", "2"], window, cx);
      dialog.cpus.update(cx, |input, cx| input.set_value("many", window, cx));
    });
    let env = |name: &str| config.env.get(name).map(String::as_str);
    assert_eq!((env("A"), env("B")), (Some("1"), Some("2")));
    assert_eq!(config.cpu, ColimaConfig::default().cpu);
  }
}
