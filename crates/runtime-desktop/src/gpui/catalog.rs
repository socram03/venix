//! The Discover tab: official plugins and user repositories rendered as
//! single-column grouped rows with Secondary install actions and a clickable
//! details modal.

use std::{
   collections::HashSet,
   ptr,
   sync::{
      Arc,
      OnceLock,
   },
};

use phoenix_runtime::{
   repos::{
      self,
      Fetch,
      Repo,
   },
   update::{
      self,
      Catalog,
      Listed,
   },
};

use super::{
   Action,
   BtnSize,
   BtnVariant,
   Builder,
   CatalogGroup,
   DesktopCompat,
   InstallProgress,
   Installed,
   OpenMenu,
   RawDiv,
   SWITCH_FN_VTBL,
   UiState,
   chrome,
   install_progress,
   matches_query,
   page,
   register_action,
   run,
};

/// Header, search/filter toolbar, configured repositories, and the single-
/// column catalog list.
pub(super) fn render_tab(
   b: &Builder,
   mut root: RawDiv,
   installed: &HashSet<String>,
   ui: &UiState,
   search: Option<crate::modal::PageField>,
) -> RawDiv {
   const GROUPS: [Option<CatalogGroup>; 4] = [
      None,
      Some(CatalogGroup::Desktop),
      Some(CatalogGroup::Partial),
      Some(CatalogGroup::Other),
   ];

   root = b.push_div(
      root,
      page::page_header(
         b,
         "Discover",
         Some("Install official and repository plugins · click any row for details"),
      ),
   );

   let dropdown = page::Dropdown {
      label:   CatalogGroup::label(ui.catalog_filter),
      open:    ui.is_open(OpenMenu::CatalogFilter),
      toggle:  Action::ToggleCatalogFilterMenu,
      options: GROUPS
         .into_iter()
         .map(|group| {
            (
               CatalogGroup::label(group),
               group == ui.catalog_filter,
               Action::SetCatalogFilter(group),
            )
         })
         .collect(),
   };
   let mut buttons = b.h_row(chrome::SPACE_SM, false);
   buttons = b.push_button(
      buttons,
      "sunbird-catalog-add-repo",
      "+ Repository",
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::AddRepository,
   );
   buttons = b.push_button(
      buttons,
      "sunbird-catalog-refresh",
      "Refresh",
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::RefreshCatalog,
   );
   let mut actions = b.h_row(chrome::SPACE_MD, false);
   actions = hide_installed(b, actions, ui.catalog_installed);
   actions = b.push_div(actions, buttons);
   let (mut root, query) = page::toolbar(b, root, search, Some(&dropdown), actions);

   repos::fetch_all(false);
   let added = repos::list();
   if !added.is_empty() {
      root = b.push_div(root, repositories(b, &added));
   }

   let (root, official) = official_items(b, root);
   let listed = added.iter().flat_map(|repo| {
      match &repo.state {
         Fetch::Loaded(items) => items.as_slice(),
         Fetch::Unfetched | Fetch::Loading | Fetch::Failed(_) => &[],
      }
   });
   let mut items = official.iter().chain(listed).peekable();
   if items.peek().is_none() && official.is_empty() {
      return root;
   }

   // A plugin counts as this entry's only when it came from the same
   // catalog, so the official entry of a plugin installed from a repository
   // still offers the official one.
   let sources = repos::sources();
   let rows: Vec<RawDiv> = items
      .filter(|item| {
         ui.catalog_filter
            .is_none_or(|group| CatalogGroup::of(item) == group)
            && matches_query(&item.name, Some(&item.description), &query)
      })
      .filter_map(|item| {
         let ours = installed.contains(&item.name) && sources.get(&item.name) == item.repo.as_ref();
         (!ours || ui.catalog_installed == Installed::Shown).then(|| item_row(b, item, ours))
      })
      .collect();
   let empty_body = if ui.catalog_installed == Installed::Hidden {
      "All matching plugins are installed, or no plugins match your filter."
   } else {
      "No plugins match the current filters."
   };
   b.push_div(
      root,
      page::grouped_list(
         b,
         "Available Plugins",
         rows,
         "Nothing here",
         empty_body,
         None,
      ),
   )
}

/// Opens a native details modal for a catalog entry when the user clicks its
/// row body.
pub(super) fn open_details(repo: Option<&str>, name: &str) {
   use crate::modal::{
      ModalButton,
      ModalSection,
      PageModalSpec,
   };

   let item = repo.map_or_else(
      || {
         if let Catalog::Loaded(items) = update::catalog() {
            items.into_iter().find(|item| item.name == name)
         } else {
            None
         }
      },
      |url| repos::find(url, name),
   );
   let Some(item) = item else {
      return;
   };

   let installed = phoenix_runtime::plugins()
      .iter()
      .any(|plugin| plugin.name == item.name)
      && repos::sources().get(&item.name) == item.repo.as_ref();

   let mut sections = Vec::new();
   if let Some(note) = item.warning.as_deref().filter(|note| !note.is_empty()) {
      sections.push(ModalSection::Notice {
         title:  "Note".to_owned(),
         text:   note.to_owned(),
         danger: false,
      });
   }
   if let Some(url) = item.repo.as_deref()
      && !repos::is_first_party(url)
   {
      sections.push(ModalSection::Notice {
         title:  format!("Third-party repository: {}", repos::label(url)),
         text:   "Sunbird does not review third-party repositories. Install only from people you \
                  trust."
            .to_owned(),
         danger: true,
      });
   }
   if !item.description.is_empty() {
      sections.push(ModalSection::Text {
         title: None,
         text:  item.description.clone(),
      });
   }
   let mut meta = Vec::new();
   match item.repo.as_deref() {
      None => meta.push("Source: Official Sunbird catalog".to_owned()),
      Some(url) if repos::is_first_party(url) => {
         meta.push(format!("Source: Venix ({})", repos::label(url)));
      },
      Some(url) => meta.push(format!("Source: {}", repos::label(url))),
   }
   match DesktopCompat::of(&item.name, &item.platform) {
      DesktopCompat::Full => meta.push("Full desktop support".to_owned()),
      DesktopCompat::Partial => meta.push("Partial desktop support".to_owned()),
      DesktopCompat::Unsupported => meta.push("Unsupported on this platform".to_owned()),
   }
   sections.push(ModalSection::Text {
      title: Some("Details".to_owned()),
      text:  meta.join("\n"),
   });

   let modal_id = Arc::new(OnceLock::<u64>::new());
   let close_id = Arc::clone(&modal_id);
   if item.platform.supported() {
      let action = item.repo.clone().map_or_else(
         || Action::InstallCatalog(item.name.clone()),
         |repo| Action::InstallFromRepo(repo, item.name.clone()),
      );
      sections.push(ModalSection::Footer(vec![ModalButton {
         label:    if installed { "Reinstall" } else { "Install" }.to_owned(),
         icon:     None,
         size:     None,
         danger:   false,
         primary:  true,
         on_press: Arc::new(move || {
            if let Some(&id) = close_id.get() {
               crate::modal::close_page(id);
            }
            run(action.clone(), ptr::null_mut(), ptr::null_mut());
         }),
      }]));
   }
   let id = crate::modal::open_page(PageModalSpec {
      title: item.name,
      sections,
      frames: Vec::new(),
   });
   let _ = modal_id.set(id);
}

/// Adds the Hide Installed tick box to `row`, or on a build without
/// Discord's `Checkbox` a button that does the same.
fn hide_installed(b: &Builder, row: RawDiv, installed: Installed) -> RawDiv {
   const ID: &str = "sunbird-catalog-hide-installed";
   let (hidden, press) = match installed {
      Installed::Shown => (false, Action::SetCatalogInstalled(Installed::Hidden)),
      Installed::Hidden => (true, Action::SetCatalogInstalled(Installed::Shown)),
   };
   if b.sym.div_push_any.is_some()
      && let Some(mut tick) = super::hosted::checkbox(
         ID,
         "Hide Installed",
         hidden,
         &raw const SWITCH_FN_VTBL,
         register_action(press.clone()),
      )
   {
      let mut wrap = b.h_row(0.0, false);
      if b.push_any(&mut wrap, &mut tick) {
         return b.push_div(row, wrap);
      }
   }
   b.push_button(
      row,
      ID,
      if hidden {
         "Show Installed"
      } else {
         "Hide Installed"
      },
      BtnVariant::Secondary,
      BtnSize::Small,
      press,
   )
}

/// The site's plugins, or under `root` a card saying why there are none yet.
/// One unreachable catalog leaves the others listed.
fn official_items(b: &Builder, root: RawDiv) -> (RawDiv, Vec<Listed>) {
   let catalog = update::catalog();
   if matches!(catalog, Catalog::Unfetched) {
      update::fetch_catalog();
   }
   match catalog {
      Catalog::Unfetched | Catalog::Loading => {
         let mut message = b.card(8.0, 14.0, chrome::RADIUS_CARD, 0.22);
         message = b.push_div(
            message,
            b.text_block(
               "Fetching catalog...",
               "Loading official plugins from assets.sunbird.tools.",
            ),
         );
         (b.push_div(root, message), Vec::new())
      },
      Catalog::Failed(err) => {
         let mut message = b.card(8.0, 14.0, chrome::RADIUS_CARD, 0.22);
         message = b.push_div(
            message,
            b.action_row(
               "sunbird-catalog-retry",
               "Could not reach catalog",
               &err,
               "Retry",
               BtnVariant::Primary,
               BtnSize::Small,
               Action::RefreshCatalog,
            ),
         );
         (b.push_div(root, message), Vec::new())
      },
      Catalog::Loaded(items) => (root, items),
   }
}

/// The repositories the user added, as a single-column grouped list.
fn repositories(b: &Builder, added: &[Repo]) -> RawDiv {
   let rows: Vec<RawDiv> = added
      .iter()
      .enumerate()
      .map(|(index, repo)| {
         let label = if repos::is_first_party(&repo.url) {
            format!("Venix ({})", repo.label())
         } else {
            repo.label()
         };
         let (status, badge) = match &repo.state {
            Fetch::Unfetched | Fetch::Loading => ("Loading...".to_owned(), None),
            Fetch::Loaded(items) => {
               (
                  format!(
                     "{} plugin{}",
                     items.len(),
                     if items.len() == 1 { "" } else { "s" }
                  ),
                  None,
               )
            },
            Fetch::Failed(err) => {
               (
                  format!("Could not load: {err}"),
                  b.chip("Error", b.theme.danger, 0.18),
               )
            },
         };
         let body = page::row_text(b, &label, None, &status, badge);
         let mut controls = b.h_row(0.0, false);
         controls = b.push_button(
            controls,
            &format!("sunbird-repo-remove-{index}"),
            "Remove",
            BtnVariant::Critical,
            BtnSize::Small,
            Action::RemoveRepository(repo.url.clone()),
         );
         page::list_row(b, body, controls, None)
      })
      .collect();
   page::grouped_list(
      b,
      "Repositories",
      rows,
      "No repositories",
      "Add a repository to browse external plugins.",
      None,
   )
}

/// One listed plugin row: left clickable body opens details, right Secondary
/// button installs or reinstalls without flooding the list with Primary CTA
/// fills.
fn item_row(b: &Builder, item: &Listed, installed: bool) -> RawDiv {
   let mut desc = item.description.clone();
   if let Some(note) = item.warning.as_deref().filter(|note| !note.is_empty()) {
      if !desc.is_empty() {
         desc.push_str(" · ");
      }
      desc.push_str(note);
   }

   // Keep at most one badge per row; carry repository name in muted meta.
   let meta = item.repo.as_deref().map(|repo| {
      if repos::is_first_party(repo) {
         "Venix".to_owned()
      } else {
         repos::label(repo)
      }
   });
   let badge = match item.repo.as_deref() {
      Some(repo) if !repos::is_first_party(repo) => b.chip("Third-party", b.theme.danger, 0.18),
      _ => b.compat_badge(DesktopCompat::of(&item.name, &item.platform)),
   };
   let body = page::row_text(b, &item.name, meta.as_deref(), &desc, badge);

   let progress = install_progress(item.repo.as_deref(), &item.name);
   let (button_label, variant) = match progress {
      Some(InstallProgress::Installing) => ("Installing...", BtnVariant::Secondary),
      Some(InstallProgress::Done(_)) => ("Installed", BtnVariant::Secondary),
      Some(InstallProgress::Failed(_)) => ("Failed", BtnVariant::Critical),
      None if installed => ("Reinstall", BtnVariant::Secondary),
      None => ("Install", BtnVariant::Secondary),
   };
   let mut controls = b.h_row(chrome::SPACE_SM, false);
   if item.platform.supported() {
      controls = b.push_button(
         controls,
         &format!("sunbird-cat-{}", item.name),
         button_label,
         variant,
         BtnSize::Small,
         item.repo.as_ref().map_or_else(
            || Action::InstallCatalog(item.name.clone()),
            |repo| Action::InstallFromRepo(repo.clone(), item.name.clone()),
         ),
      );
   }
   page::list_row(
      b,
      body,
      controls,
      Some(Action::OpenCatalogItem(
         item.repo.clone(),
         item.name.clone(),
      )),
   )
}
