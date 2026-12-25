// SPDX-License-Identifier: GPL-3.0-only

//! The layout for touch screens. It replaces the header bar, the side bar and all pages of [`crate::view`] while the
//! compositor is in tablet mode, and shares all state and logic with them.

use std::{collections::HashMap, path::Path};

use cosmic::{
    Apply, Element, action,
    app::Task,
    cosmic_config::{self, CosmicConfigEntry, cosmic_config_derive::CosmicConfigEntry},
    iced::{
        Alignment, Background, Color, ContentFit, Length, Rectangle, Size, Vector,
        core::{
            text::{Ellipsize, EllipsizeHeightLimit},
            widget::operation,
        },
        keyboard::{Key, Modifiers, key::Named},
        widget::scrollable::{self, AbsoluteOffset},
    },
    theme, widget,
};

use crate::{
    App, BackendName, ContextPage, DialogPage, Message, Selected,
    app_id::AppId,
    app_info::{AppInfo, AppKind, AppUrl},
    debian,
    explore::ExplorePage,
    fl,
    nav::NavPage,
    operation::{Operation, OperationKind},
    preview_cache,
    screenshot_image::wanted_around,
    search::SearchResult,
    storage::{Estimate, Space, Verdict, directory_size, format_size},
    swipe::{Swipe, swipe_area},
};

/// Smallest size of anything that can be touched
const TOUCH: f32 = 48.0;
/// Height of the screenshots on the page of an application
pub const STRIP_HEIGHT: f32 = 300.0;
const CARD_HEIGHT: f32 = 104.0;
const CARD_MIN_WIDTH: f32 = 340.0;
const CARD_ICON: u16 = 64;
/// `CARD_ICON` on the screen, which has a scale of 1.5
pub const ICON_PIXELS: u32 = 96;
const GAP: u16 = 12;
const MARGIN: u16 = 24;
/// Pages wider than this place details next to the description
const WIDE: f32 = 1000.0;
/// Pages below this width, as in a split screen, put less next to each other
const NARROW: f32 = 520.0;
/// Pages below this height, as in a split screen, have smaller screenshots
const LOW: f32 = 520.0;
/// Results on one page. More would be slow to lay out, and nobody scrolls that far.
pub const MAX_CARDS: usize = 60;
/// More columns than the start page has on this screen
pub const MAX_START_COLUMNS: usize = 4;
/// A longer description starts folded
const SHORT_TEXT: usize = 700;
/// Metadata is fetched again when it is older than this
const METADATA_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// Opening the page asks for updates again when the list is older than this
pub const UPDATES_AGE: std::time::Duration = std::time::Duration::from_secs(600);
/// Sizes are measured again when they are older than this
const USAGE_AGE: std::time::Duration = std::time::Duration::from_secs(300);

/// Time after the start in which the store does not fetch metadata, because the user looks around then
const REFRESH_DELAY: std::time::Duration = std::time::Duration::from_secs(15);

pub const COMPOSITOR_ID: &str = "com.system76.CosmicComp";

/// The one key of the compositor's configuration that matters here
#[derive(Clone, Debug, Default, Eq, PartialEq, CosmicConfigEntry)]
#[version = 1]
pub struct CompositorConfig {
    pub tablet_mode: bool,
}

impl CompositorConfig {
    pub fn load() -> Self {
        match cosmic_config::Config::new(COMPOSITOR_ID, 1) {
            Ok(config) => Self::get_entry(&config).unwrap_or_else(|(_, config)| config),
            Err(_) => Self::default(),
        }
    }
}

/// The compositor sends Alt+Left for a swipe from the edge of the screen
pub fn is_back(key: &Key, modifiers: Modifiers) -> bool {
    match key {
        Key::Named(Named::ArrowLeft) => modifiers == Modifiers::ALT,
        Key::Named(Named::BrowserBack) => true,
        _ => false,
    }
}

/// Whether `message` leaves the current page or replaces what is on it, and scrolls afterwards
fn moves_page(message: &Message) -> bool {
    matches!(
        message,
        Message::CategoryResults(..)
            | Message::ExplorePage(_)
            | Message::SearchResults(..)
            | Message::Select(..)
            | Message::SelectCategoryResult(_)
            | Message::SelectExploreResult(..)
            | Message::SelectInstalled(_)
            | Message::SelectSearchResult(_)
            | Message::SelectUpdates(_)
            | Message::SelectedSource(_)
    )
}

/// Reads how far a scrollable is scrolled
struct ReadOffset {
    id: widget::Id,
    offset: Option<AbsoluteOffset>,
}

impl operation::Operation<AbsoluteOffset> for ReadOffset {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn operation::Operation<AbsoluteOffset>)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        id: Option<&widget::Id>,
        _bounds: Rectangle,
        _content_bounds: Rectangle,
        translation: Vector,
        _state: &mut dyn operation::Scrollable,
    ) {
        if id == Some(&self.id) {
            self.offset = Some(AbsoluteOffset {
                x: translation.x,
                y: translation.y,
            });
        }
    }

    fn finish(&self) -> operation::Outcome<AbsoluteOffset> {
        self.offset
            .map_or(operation::Outcome::None, operation::Outcome::Some)
    }
}

/// Rows of cards that a section of the start page has
pub fn start_page_rows(page: ExplorePage) -> usize {
    if page == ExplorePage::PopularApps {
        4
    } else {
        2
    }
}

/// Number of columns and width of a card
fn columns(width: f32) -> (usize, f32) {
    let gap = f32::from(GAP);
    let cols = (((width + gap) / (CARD_MIN_WIDTH + gap)) as usize).clamp(1, MAX_START_COLUMNS);
    let card = (width - gap * (cols - 1) as f32) / cols as f32;
    (cols, card.floor())
}

/// Cut a text at the end of a line or a word
fn shorten(text: &str, max: usize) -> Option<&str> {
    let (limit, _) = text.char_indices().nth(max)?;
    let head = &text[..limit];
    let end = head
        .rfind('\n')
        .filter(|x| *x > limit / 2)
        .or_else(|| head.rfind(' '))
        .unwrap_or(limit);
    Some(head[..end].trim_end())
}

/// Installed applications with the size of the application and of its data, largest first
fn by_size<T>(mut list: Vec<(T, u64, u64)>) -> Vec<(T, u64, u64)> {
    list.sort_by_key(|(_, app, data)| std::cmp::Reverse(app + data));
    list
}

#[derive(Clone, Copy)]
enum Look {
    /// A card that can be pressed
    Card,
    /// A round button, filled if it is the current one
    Pill(bool),
    /// No background until it is pressed
    Plain,
}

fn button_class(look: Look) -> theme::Button {
    let style = move |theme: &cosmic::Theme, pressed: bool, hovered: bool| {
        let cosmic = theme.cosmic();
        let component = &cosmic.background(false).component;
        let radius = match look {
            Look::Card => cosmic.radius_m(),
            Look::Pill(_) => cosmic.radius_xl(),
            Look::Plain => cosmic.radius_s(),
        };
        let mut style = widget::button::Style::new();
        style.border_radius = radius.into();
        let (rest, on) = match look {
            Look::Pill(true) => (Some(cosmic.accent_button.base), cosmic.accent_button.on),
            Look::Card | Look::Pill(false) => (Some(component.base), component.on),
            Look::Plain => (None, component.on),
        };
        let background = if pressed {
            Some(match look {
                Look::Pill(true) => cosmic.accent_button.pressed,
                _ => component.pressed,
            })
        } else if hovered {
            Some(match look {
                Look::Pill(true) => cosmic.accent_button.hover,
                _ => component.hover,
            })
        } else {
            rest
        };
        style.background = background.map(|x| Background::Color(x.into()));
        style.text_color = Some(on.into());
        style.icon_color = Some(on.into());
        style
    };
    theme::Button::Custom {
        active: Box::new(move |_, theme| style(theme, false, false)),
        disabled: Box::new(move |theme| style(theme, false, false)),
        hovered: Box::new(move |_, theme| style(theme, false, true)),
        pressed: Box::new(move |_, theme| style(theme, true, true)),
    }
}

fn faded(theme: &cosmic::Theme) -> cosmic::iced::widget::text::Style {
    let mut color = Color::from(theme.cosmic().on_bg_color());
    color.a = 0.7;
    cosmic::iced::widget::text::Style {
        color: Some(color),
        ..Default::default()
    }
}

/// Text that is less important than its neighbours
fn note<'a>(text: impl Into<std::borrow::Cow<'a, str>> + 'a) -> Element<'a, Message> {
    widget::text::body(text)
        .class(theme::Text::Custom(faded))
        .into()
}

fn lines<'a>(
    text: widget::Text<'a, cosmic::Theme>,
    count: usize,
) -> widget::Text<'a, cosmic::Theme> {
    text.ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(count)))
}

fn symbol(name: &'static str, size: u16) -> widget::icon::Icon {
    crate::icon_cache::icon_cache_icon(name, size)
}

/// A button with a text, large enough for a finger
fn action_button<'a>(
    text: String,
    class: theme::Button,
    message: Option<Message>,
) -> Element<'a, Message> {
    widget::text::heading(text)
        .apply(widget::container)
        .center_y(Length::Fill)
        .apply(widget::button::custom)
        .height(TOUCH)
        .padding([0, 24])
        .class(class)
        .on_press_maybe(message)
        .into()
}

/// A small control in a row that can be touched everywhere
pub fn touch_row<'a>(
    control: impl Into<Element<'a, Message>>,
    message: Message,
) -> Element<'a, Message> {
    widget::container(control)
        .width(Length::Fill)
        .center_y(TOUCH)
        .apply(widget::mouse_area)
        .on_press(message)
        .into()
}

fn icon_button<'a>(name: &'static str, message: Message) -> Element<'a, Message> {
    symbol(name, 20)
        .apply(widget::container)
        .center(TOUCH)
        .apply(widget::button::custom)
        .padding(0)
        .class(button_class(Look::Plain))
        .on_press(message)
        .into()
}

fn picture(icon: Option<&widget::icon::Handle>, size: u16) -> Element<'_, Message> {
    match icon {
        Some(icon) => widget::icon::icon(icon.clone()).size(size).into(),
        None => widget::space().width(size).height(size).into(),
    }
}

fn bar<'a>(part: f32) -> Element<'a, Message> {
    widget::determinate_linear(part)
        .width(Length::Fill)
        .girth(Length::Fixed(6.0))
        .into()
}

fn grid<'a>(cards: Vec<Element<'a, Message>>, cols: usize) -> Element<'a, Message> {
    let mut column = widget::column::with_capacity(cards.len().div_ceil(cols)).spacing(GAP);
    let mut cards = cards.into_iter();
    loop {
        let row: Vec<_> = cards.by_ref().take(cols).collect();
        if row.is_empty() {
            break;
        }
        column = column.push(widget::row::with_children(row).spacing(GAP));
    }
    column.into()
}

impl App {
    /// The sections of the start page
    pub fn explore_pages(&self) -> &'static [ExplorePage] {
        if self.tablet {
            ExplorePage::tablet()
        } else {
            ExplorePage::all()
        }
    }

    /// The page reports its position only when it is about to change, because each message builds it anew. Returns
    /// the message to handle now, or the task that brings it back together with the position.
    pub fn read_offset_first(&mut self, message: Message) -> Result<Message, Task<Message>> {
        match message {
            Message::ScrolledTo(context, offset, message) => {
                if context == self.scroll_context()
                    && let Some(offset) = offset
                {
                    self.scroll_offsets.insert(context, offset);
                }
                Ok(*message)
            }
            message if self.tablet && moves_page(&message) => {
                let context = self.scroll_context();
                let read = ReadOffset {
                    id: self.scrollable_id.clone(),
                    offset: None,
                };
                let mut message = Some(Box::new(message));
                // `collect` answers without a window, too, so that the message is never lost
                Err(cosmic::iced::runtime::task::widget(read)
                    .collect()
                    .map(move |offsets| match message.take() {
                        Some(message) => action::app(Message::ScrolledTo(
                            context,
                            offsets.first().copied(),
                            message,
                        )),
                        None => action::none(),
                    }))
            }
            message => Ok(message),
        }
    }

    pub fn nav_page(&self) -> NavPage {
        self.nav_model
            .active_data::<NavPage>()
            .copied()
            .unwrap_or_default()
    }

    fn is_narrow(&self) -> bool {
        self.size.get().is_some_and(|x| x.width < NARROW)
    }

    /// Height of the screenshots on the page of an application, so that a whole one is visible
    fn strip_height(&self) -> f32 {
        if self.size.get().is_some_and(|x| x.height < LOW) {
            STRIP_HEIGHT * 0.6
        } else {
            STRIP_HEIGHT
        }
    }

    pub fn free_space(&self) -> Option<Space> {
        // An installation of the user is used only if somebody set one up, so the system decides
        Space::of(Path::new("/var/lib/flatpak"))
    }

    /// One step back, or nothing on the start page
    pub fn back(&mut self) -> Task<Message> {
        if let Some(selected) = &mut self.selected_opt
            && selected.screenshot_gallery
        {
            selected.screenshot_gallery = false;
            selected.screenshot_full = None;
            return Task::none();
        }
        if !self.dialog_pages.is_empty() {
            return self.handle_update(Message::DialogCancel);
        }
        if self.core.window.show_context {
            self.core.window.show_context = false;
            return Task::none();
        }
        if self.selected_opt.is_some() {
            return self.handle_update(Message::SelectNone);
        }
        if self.search_results.is_some() || !self.search_input.is_empty() {
            return self.handle_update(Message::SearchClear);
        }
        if self.explore_page_opt.is_some() {
            return self.handle_update(Message::ExplorePage(None));
        }
        if self.nav_page() != NavPage::Explore {
            return self.handle_update(Message::SelectNavPage(NavPage::Explore));
        }
        Task::none()
    }

    /// Ask for new metadata if what is on the disk is old. The store works with the old one meanwhile.
    pub fn refresh_if_old(&self) -> Task<Message> {
        let backends = self.backends.clone();
        Task::future(async move {
            tokio::time::sleep(REFRESH_DELAY).await;
            let old = tokio::task::spawn_blocking(move || {
                backends.values().any(|x| x.is_older_than(METADATA_AGE))
            })
            .await
            .unwrap_or(false);
            if old {
                action::app(Message::RefreshIfOld)
            } else {
                action::none()
            }
        })
    }

    /// Find out what the selected application would cost
    pub fn plan_selected(&mut self) -> Task<Message> {
        let Some(selected) = &self.selected_opt else {
            return Task::none();
        };
        if !self.tablet {
            return Task::none();
        }
        if self.is_installed(selected.backend_name, &selected.id, &selected.info) {
            return if self.usage.is_empty() {
                self.load_usage()
            } else {
                Task::none()
            };
        }
        let Some(backend) = self.backends.get(&selected.backend_name).cloned() else {
            return Task::none();
        };
        let id = selected.id.clone();
        let op = Operation {
            kind: OperationKind::Install,
            backend_name: selected.backend_name,
            package_ids: vec![id.clone()],
            infos: vec![selected.info.clone()],
        };
        Task::future(async move {
            let cost = tokio::task::spawn_blocking(move || match backend.plan(&op) {
                Ok(steps) => steps.map(|steps| Estimate::new(&steps, 1)),
                Err(err) => {
                    log::warn!("failed to plan {:?}: {}", op.package_ids, err);
                    None
                }
            })
            .await
            .unwrap_or(None);
            action::app(Message::Planned(id, cost))
        })
    }

    /// Look for a smaller package of the distribution if the selected application costs a lot
    pub fn find_package(&self) -> Task<Message> {
        let Some(selected) = &self.selected_opt else {
            return Task::none();
        };
        let Some(Some(cost)) = selected.cost.clone() else {
            return Task::none();
        };
        if !debian::is_worth_a_look(&cost) || selected.package.is_some() {
            return Task::none();
        }
        let id = selected.id.clone();
        let homepages: Vec<String> = selected
            .info
            .urls
            .iter()
            .filter_map(|x| match x {
                AppUrl::Homepage(url) => Some(url.clone()),
                _ => None,
            })
            .collect();
        Task::future(async move {
            tokio::task::spawn_blocking(move || {
                debian::find(id.normalized(), &homepages)
                    .filter(|x| x.is_better_than(&cost))
                    .map(|x| Message::PackageFound(id, x))
            })
            .await
            .ok()
            .flatten()
            .map_or(action::none(), action::app)
        })
    }

    /// A button of a dialog, large enough for a finger on a tablet
    pub fn dialog_button<'a>(
        &self,
        text: String,
        class: theme::Button,
        message: Message,
    ) -> Element<'a, Message> {
        if self.tablet {
            action_button(text, class, Some(message))
        } else {
            widget::button::text(text)
                .class(class)
                .on_press(message)
                .into()
        }
    }

    /// One screenshot on the whole screen. Swipe to the sides for the others, up or down or tap to close it.
    pub fn tablet_gallery(&self) -> Option<Element<'_, Message>> {
        let selected = self.selected_opt.as_ref()?;
        if !selected.screenshot_gallery {
            return None;
        }
        let shown = selected.screenshot_shown;
        let count = selected.info.screenshots.len();
        let image = selected
            .screenshot_full
            .as_ref()
            .filter(|x| x.0 == shown)
            .map(|x| &x.1)
            .or_else(|| selected.screenshot_images.get(&shown));
        let picture: Element<'_, Message> = match image {
            Some(image) => widget::image(image.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(ContentFit::Contain)
                .into(),
            None => widget::container(widget::text::body(fl!("loading")))
                .center(Length::Fill)
                .into(),
        };
        let dots = (0..count).map(|i| {
            widget::container(widget::space::horizontal())
                .width(8.0)
                .height(8.0)
                .class(theme::Container::custom(move |theme| {
                    let mut color: Color = theme.cosmic().on_bg_color().into();
                    color.a = if i == shown { 1.0 } else { 0.35 };
                    widget::container::Style {
                        background: Some(Background::Color(color)),
                        border: cosmic::iced::Border {
                            radius: 4.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }
                }))
                .into()
        });
        let mut column = widget::column::with_capacity(2)
            .align_x(Alignment::Center)
            .push(swipe_area(picture, |swipe| match swipe {
                Swipe::Previous => Message::ScreenshotGalleryPrev,
                Swipe::Next => Message::ScreenshotGalleryNext,
                Swipe::Tap | Swipe::Away => Message::ScreenshotGallery(false),
            }));
        if count > 1 {
            column = column.push(
                widget::row::with_children(dots.collect::<Vec<_>>())
                    .spacing(8)
                    .apply(widget::container)
                    .padding(10),
            );
        }
        Some(
            widget::container(column)
                .width(Length::Fill)
                .height(Length::Fill)
                .class(theme::Container::custom(|theme| widget::container::Style {
                    background: Some(Background::Color(theme.cosmic().bg_color().into())),
                    ..Default::default()
                }))
                .into(),
        )
    }

    /// Measure what is installed, unless that was done a moment ago
    pub fn load_usage_if_old(&mut self) -> Task<Message> {
        if self.usage_loaded.is_some_and(|x| x.elapsed() < USAGE_AGE) {
            return Task::none();
        }
        self.load_usage()
    }

    /// Measure what is installed
    pub fn load_usage(&mut self) -> Task<Message> {
        if !self.backends.is_empty() {
            self.usage_loaded = Some(std::time::Instant::now());
        }
        let tasks = self.backends.iter().map(|(name, backend)| {
            let name = *name;
            let backend = backend.clone();
            Task::future(async move {
                tokio::task::spawn_blocking(move || match backend.usage() {
                    Ok(Some(usage)) => {
                        let data = dirs::home_dir().map(|x| x.join(".var/app"));
                        let sizes = usage
                            .apps
                            .keys()
                            .filter_map(|id| {
                                Some((id.clone(), directory_size(&data.as_ref()?.join(id))))
                            })
                            .collect::<HashMap<_, _>>();
                        action::app(Message::Usage(name, usage, sizes))
                    }
                    Ok(None) => action::none(),
                    Err(err) => {
                        log::warn!("failed to measure {}: {}", name, err);
                        action::none()
                    }
                })
                .await
                .unwrap_or(action::none())
            })
        });
        Task::batch(tasks)
    }

    /// Decode the shown screenshot in the size of the screen
    pub fn load_full_screenshot(&mut self) -> Task<Message> {
        if !self.tablet {
            return Task::none();
        }
        let size = self.size.get().unwrap_or(Size::new(1280.0, 800.0));
        let Some(selected) = &mut self.selected_opt else {
            return Task::none();
        };
        selected.screenshot_full = None;
        let i = selected.screenshot_shown;
        selected
            .screenshots_wanted
            .extend(wanted_around(i, selected.info.screenshots.len()));
        let Some(screenshot) = selected.info.screenshots.get(i) else {
            return Task::none();
        };
        let url = screenshot.url.clone();
        let version = selected.info.version().to_string();
        Task::future(async move {
            tokio::task::spawn_blocking(move || {
                let data = preview_cache::get_cached(&url, &version)?;
                let (width, height, rgba) = crate::screenshot_image::decode_scaled(
                    &data,
                    size.width as u32,
                    size.height as u32,
                )?;
                Some(Message::ScreenshotFull(i, url, width, height, rgba))
            })
            .await
            .ok()
            .flatten()
            .map_or(action::none(), action::app)
        })
    }

    pub fn tablet_view(&self) -> Element<'_, Message> {
        widget::responsive(move |size| {
            self.size.set(Some(size));
            let page = self
                .tablet_page(size)
                .apply(widget::container)
                .padding([4, MARGIN, MARGIN, MARGIN])
                .width(Length::Fill)
                .apply(widget::scrollable)
                .id(self.scrollable_id.clone())
                .height(Length::Fill);
            widget::column::with_capacity(2)
                .push(self.top_bar(size))
                .push(widget::id_container(page, self.scrollable_id.clone()))
                .into()
        })
        .into()
    }

    fn top_bar(&self, size: Size) -> Element<'_, Message> {
        let inside = self.selected_opt.is_some()
            || self.explore_page_opt.is_some()
            || !matches!(
                self.nav_page(),
                NavPage::Explore | NavPage::Installed | NavPage::Updates
            );
        let search = widget::text_input::search_input(fl!("search-apps"), &self.search_input)
            .id(self.search_id.clone())
            .on_input(Message::SearchInput)
            .on_submit(Message::SearchSubmit)
            .size(16)
            .padding([9, 12])
            .width(Length::Fill)
            .apply(|input| {
                if self.search_input.is_empty() {
                    input
                } else {
                    input.on_clear(Message::SearchClear)
                }
            });
        let current = (!inside && self.search_results.is_none()).then(|| self.nav_page());
        let updates = self.updates.as_ref().map_or(0, Vec::len);
        let tabs = [
            (NavPage::Explore, "store-home-symbolic", fl!("discover")),
            (
                NavPage::Installed,
                "store-installed-symbolic",
                fl!("installed-short"),
            ),
            (
                NavPage::Updates,
                "store-updates-symbolic",
                if updates > 0 {
                    format!("{} ({updates})", fl!("updates"))
                } else {
                    fl!("updates")
                },
            ),
        ];
        let wide = size.width >= WIDE;
        let narrow = size.width < NARROW;
        let tabs = tabs.into_iter().map(|(page, icon, title)| {
            let label: Element<_> = if narrow {
                widget::column::with_capacity(2)
                    .push(symbol(icon, 20))
                    .push(lines(widget::text::caption(title), 1))
                    .align_x(Alignment::Center)
                    .into()
            } else {
                widget::row::with_capacity(2)
                    .push(symbol(icon, 20))
                    .push(widget::text::heading(title))
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into()
            };
            widget::container(label)
                .center_y(Length::Fill)
                .apply(|x| if wide { x } else { x.center_x(Length::Fill) })
                .apply(widget::button::custom)
                .height(TOUCH)
                .width(if wide { Length::Shrink } else { Length::Fill })
                .padding([0, if narrow { 6 } else { 18 }])
                .class(button_class(if current == Some(page) {
                    Look::Pill(true)
                } else {
                    Look::Pill(false)
                }))
                .on_press(Message::SelectNavPage(page))
                .into()
        });
        let tabs = widget::row::with_children(tabs.collect::<Vec<_>>()).spacing(8);
        let mut row = widget::row::with_capacity(3)
            .spacing(GAP)
            .align_y(Alignment::Center);
        if inside {
            row = row.push(icon_button("go-previous-symbolic", Message::Back));
        }
        row = row.push(search);
        let content: Element<_> = if wide {
            row.push(tabs).into()
        } else {
            widget::column::with_capacity(2)
                .push(row)
                .push(tabs)
                .spacing(GAP)
                .into()
        };
        widget::container(content)
            .padding([14, MARGIN, 12, MARGIN])
            .into()
    }

    fn tablet_page(&self, size: Size) -> Element<'_, Message> {
        let width = size.width - 2.0 * f32::from(MARGIN);
        // What is left below the top bar, for messages in the middle of an empty page
        let height = (size.height - 160.0).max(120.0);
        if let Some(selected) = &self.selected_opt {
            return self.app_page(selected, width);
        }
        if let Some((input, results)) = &self.search_results {
            if results.is_empty() {
                return message_page(fl!("no-results", search = input.as_str()), None, height);
            }
            return self.cards(results, results.len(), width, Message::SelectSearchResult);
        }
        match self.nav_page() {
            NavPage::Explore => match self.explore_page_opt {
                Some(page) => {
                    let mut column = widget::column::with_capacity(2)
                        .spacing(16)
                        .push(widget::text::title2(page.title()));
                    if let Some(results) = self.explore_results.get(&page) {
                        column = column.push(self.cards(results, results.len(), width, move |i| {
                            Message::SelectExploreResult(page, i)
                        }));
                    }
                    column.into()
                }
                None => self.discover_page(width, height),
            },
            NavPage::Installed => self.installed_page(width, height),
            NavPage::Updates => self.updates_page(height),
            page => {
                let mut column = widget::column::with_capacity(2)
                    .spacing(16)
                    .push(widget::text::title2(page.title()));
                match &self.category_results {
                    Some((_, results)) => {
                        column = column.push(self.cards(
                            results,
                            results.len(),
                            width,
                            Message::SelectCategoryResult,
                        ));
                    }
                    None => column = column.push(loading_page(height)),
                }
                column.into()
            }
        }
    }

    fn cards<'a>(
        &'a self,
        results: &'a [SearchResult],
        count: usize,
        width: f32,
        message: impl Fn(usize) -> Message,
    ) -> Element<'a, Message> {
        let (cols, card_width) = columns(width);
        let cards = results
            .iter()
            .take(count.min(MAX_CARDS))
            .enumerate()
            .map(|(i, result)| self.card(result, card_width, message(i)))
            .collect();
        grid(cards, cols)
    }

    fn card<'a>(
        &'a self,
        result: &'a SearchResult,
        width: f32,
        message: Message,
    ) -> Element<'a, Message> {
        let installed = self.is_installed(result.backend_name, &result.id, &result.info);
        let mut text = widget::column::with_capacity(3)
            .spacing(2)
            .width(Length::Fill)
            .push(lines(widget::text::heading(&result.info.name), 1));
        if installed {
            text = text
                .push(
                    lines(widget::text::body(&result.info.summary), 1)
                        .class(theme::Text::Custom(faded)),
                )
                .push(
                    widget::row::with_capacity(2)
                        .push(symbol("object-select-symbolic", 14))
                        .push(widget::text::caption(fl!("installed-short")))
                        .spacing(4)
                        .align_y(Alignment::Center),
                );
        } else {
            text = text.push(
                lines(widget::text::body(&result.info.summary), 2)
                    .class(theme::Text::Custom(faded)),
            );
        }
        widget::row::with_capacity(2)
            .push(picture(result.icon_opt.as_ref(), CARD_ICON))
            .push(text)
            .spacing(16)
            .align_y(Alignment::Center)
            .height(Length::Fill)
            .apply(widget::button::custom)
            .padding([0, 16])
            .width(width)
            .height(CARD_HEIGHT)
            .class(button_class(Look::Card))
            .on_press(message)
            .into()
    }

    fn discover_page(&self, width: f32, height: f32) -> Element<'_, Message> {
        if self.explore_results.is_empty() {
            return loading_page(height);
        }
        let (cols, _) = columns(width);
        let mut column = widget::column::with_capacity(8).spacing(28);

        let chips = NavPage::all().iter().filter(|page| {
            page.categories().is_some() && !matches!(page, NavPage::Applets | NavPage::Develop)
        });
        let chips = chips.map(|page| {
            widget::row::with_capacity(2)
                .push(page.icon())
                .push(widget::text::body(page.title()))
                .spacing(8)
                .align_y(Alignment::Center)
                .apply(widget::container)
                .center_y(Length::Fill)
                .apply(widget::button::custom)
                .height(TOUCH)
                .padding([0, 18])
                .class(button_class(Look::Pill(false)))
                .on_press(Message::SelectNavPage(*page))
                .into()
        });
        column = column.push(
            widget::row::with_children(chips.collect::<Vec<_>>())
                .spacing(8)
                .apply(widget::scrollable::horizontal)
                .direction(hidden_horizontal())
                .width(Length::Fill),
        );

        if let Some(space) = self.space.filter(Space::is_tight) {
            column = column.push(warning(fl!("space-low"), Some(space)));
        }

        for &page in self.explore_pages() {
            let Some(results) = self.explore_results.get(&page).filter(|x| !x.is_empty()) else {
                continue;
            };
            let count = start_page_rows(page) * cols;
            // Never a row that is not full
            let count = if results.len() >= count {
                count
            } else {
                (results.len() / cols).max(1) * cols
            };
            let mut header = widget::row::with_capacity(2)
                .align_y(Alignment::Center)
                .height(TOUCH)
                .push(widget::text::title3(page.title()).width(Length::Fill));
            if results.len() > count {
                header = header.push(
                    widget::row::with_capacity(2)
                        .push(widget::text::body(fl!("see-all")))
                        .push(symbol("go-next-symbolic", 16))
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .apply(widget::container)
                        .center_y(Length::Fill)
                        .apply(widget::button::custom)
                        .height(TOUCH)
                        .padding([0, 12])
                        .class(button_class(Look::Plain))
                        .on_press(Message::ExplorePage(Some(page))),
                );
            }
            column = column.push(
                widget::column::with_capacity(2)
                    .spacing(4)
                    .push(header)
                    .push(self.cards(results, count, width, move |i| {
                        Message::SelectExploreResult(page, i)
                    })),
            );
        }
        column.into()
    }

    /// The running operation on an application: its number and how far it is
    fn progress_of(&self, backend_name: BackendName, id: &AppId) -> Option<(u64, f32)> {
        self.pending_operations
            .iter()
            .find_map(|(op_id, (op, part))| {
                (op.backend_name == backend_name && op.package_ids.contains(id))
                    .then_some((*op_id, *part))
            })
    }

    fn is_waiting(&self, backend_name: BackendName, id: &AppId) -> bool {
        self.waiting_installed
            .iter()
            .chain(&self.waiting_updates)
            .any(|(name, _, waiting)| *name == backend_name && waiting == id)
    }

    fn update_of(&self, backend_name: BackendName, id: &AppId) -> bool {
        self.updates.as_ref().is_some_and(|x| {
            x.iter()
                .any(|(name, x)| *name == backend_name && x.id == *id)
        })
    }

    /// Install, open, update and remove buttons, or the progress
    fn main_actions<'a>(&'a self, selected: &'a Selected) -> Element<'a, Message> {
        let backend_name = selected.backend_name;
        let id = &selected.id;
        let info = &selected.info;
        let start = |kind| Message::Operation(kind, backend_name, id.clone(), info.clone());
        if let Some((op, part)) = self.progress_of(backend_name, id) {
            return widget::row::with_capacity(3)
                .push(bar(part))
                .push(widget::text::body(format!("{:.0} %", part * 100.0)))
                .push(action_button(
                    fl!("cancel"),
                    theme::Button::Standard,
                    Some(Message::CancelOperation(op)),
                ))
                .spacing(16)
                .align_y(Alignment::Center)
                .apply(widget::container)
                .max_width(480)
                .into();
        }
        if self.is_waiting(backend_name, id) {
            return widget::container(widget::indeterminate_linear().width(120.0))
                .center_y(TOUCH)
                .into();
        }
        let mut buttons = Vec::with_capacity(3);
        if self.is_installed(backend_name, id, info) {
            if let Some(desktop_id) = info.desktop_ids.first() {
                buttons.push(action_button(
                    fl!("open"),
                    theme::Button::Suggested,
                    Some(Message::OpenDesktopId(desktop_id.clone())),
                ));
            }
            if self.update_of(backend_name, id) {
                buttons.push(action_button(
                    fl!("update"),
                    theme::Button::Standard,
                    Some(start(OperationKind::Update)),
                ));
            }
            buttons.push(action_button(
                fl!("uninstall"),
                theme::Button::Standard,
                Some(Message::DialogPage(DialogPage::Uninstall(
                    backend_name,
                    id.clone(),
                    info.clone(),
                ))),
            ));
        } else {
            let fits = match (&selected.cost, self.space) {
                (Some(Some(cost)), Some(space)) => cost.verdict(space.free) != Verdict::TooLarge,
                _ => true,
            };
            buttons.push(action_button(
                fl!("install"),
                theme::Button::Suggested,
                fits.then(|| start(OperationKind::Install)),
            ));
        }
        if self.is_narrow() {
            widget::flex_row(buttons).spacing(GAP).into()
        } else {
            widget::row::with_children(buttons).spacing(GAP).into()
        }
    }

    /// What the application costs, or takes already
    fn cost_text<'a>(&'a self, selected: &'a Selected) -> Element<'a, Message> {
        let mut column = widget::column::with_capacity(3).spacing(4);
        if self.is_installed(selected.backend_name, &selected.id, &selected.info) {
            let app = self
                .usage
                .get(&selected.backend_name)
                .and_then(|x| x.apps.get(selected.id.normalized()));
            if let Some(app) = app {
                column = column.push(note(self.size_text(selected.id.normalized(), *app)));
            }
            return column.into();
        }
        match &selected.cost {
            None => column = column.push(note(fl!("cost-loading"))),
            Some(None) => column = column.push(note(fl!("cost-unknown"))),
            Some(Some(cost)) => {
                column = column.push(widget::text::body(fl!(
                    "cost",
                    download = format_size(cost.download),
                    installed = format_size(cost.installed)
                )));
                // Translations and the like are not worth a line
                if cost.shared > cost.installed / 10 {
                    column = column.push(note(if cost.runtimes.is_empty() {
                        fl!("cost-shared-short", size = format_size(cost.shared))
                    } else {
                        fl!(
                            "cost-shared",
                            size = format_size(cost.shared),
                            runtimes = cost.runtimes.join(", ")
                        )
                    }));
                }
                if let Some(space) = self.space {
                    column = column.push(match cost.verdict(space.free) {
                        Verdict::Fits => note(fl!("space-free", free = format_size(space.free))),
                        Verdict::Tight => warning(
                            fl!(
                                "space-tight",
                                free = format_size(space.free.saturating_sub(cost.installed))
                            ),
                            None,
                        ),
                        Verdict::TooLarge => {
                            warning(fl!("space-too-small", free = format_size(space.free)), None)
                        }
                    });
                }
            }
        }
        if let Some(package) = &selected.package {
            column = column.push(widget::text::body(fl!(
                "smaller-package",
                name = package.name.as_str(),
                size = format_size(package.installed)
            )));
            column = column.push(
                widget::text::monotext(format!(
                    "sudo apt install --no-install-recommends {}",
                    package.name
                ))
                .class(theme::Text::Custom(faded)),
            );
        }
        column.into()
    }

    fn app_page<'a>(&'a self, selected: &'a Selected, width: f32) -> Element<'a, Message> {
        let info = &selected.info;
        let narrow = self.is_narrow();
        let strip_height = self.strip_height();
        let mut column = widget::column::with_capacity(8).spacing(24);

        let mut title = widget::column::with_capacity(4)
            .spacing(4)
            .width(Length::Fill)
            .push(widget::text::title1(&info.name));
        if !info.developer_name.is_empty() {
            title = title.push(note(info.developer_name.as_str()));
        }
        title = title.push(widget::text::body(&info.summary));
        column = column.push(
            widget::row::with_capacity(2)
                .push(picture(
                    selected.icon_opt.as_ref(),
                    if narrow { 80 } else { 112 },
                ))
                .push(title)
                .spacing(if narrow { 16 } else { 24 })
                .align_y(Alignment::Center),
        );
        column = column.push(
            widget::column::with_capacity(2)
                .push(self.main_actions(selected))
                .push(self.cost_text(selected))
                .spacing(GAP),
        );

        if !info.screenshots.is_empty() {
            let strip = info.screenshots.iter().enumerate().map(|(i, _)| {
                match selected.screenshot_images.get(&i) {
                    Some(image) => widget::image(image.clone())
                        .height(strip_height)
                        .content_fit(ContentFit::Contain)
                        .border_radius([8.0; 4])
                        .apply(widget::button::custom)
                        .padding(0)
                        .class(button_class(Look::Plain))
                        .on_press(Message::ScreenshotOpen(i))
                        .into(),
                    None => widget::container(widget::text::body(fl!("loading")))
                        .center_x(480.0)
                        .center_y(strip_height)
                        .class(theme::Container::Card)
                        .apply(cosmic::iced::widget::sensor)
                        .key((info.source_id.clone(), i))
                        .anticipate(480.0)
                        .on_show(move |_| Message::ScreenshotWanted(i))
                        .into(),
                }
            });
            column = column.push(
                widget::row::with_children(strip.collect::<Vec<_>>())
                    .spacing(GAP)
                    .apply(widget::scrollable::horizontal)
                    .direction(hidden_horizontal())
                    .width(Length::Fill),
            );
        }

        let about = {
            let mut about = widget::column::with_capacity(3)
                .spacing(8)
                .push(widget::text::title4(fl!("about-app")));
            match shorten(&info.description, SHORT_TEXT) {
                Some(short) if !self.show_more => {
                    about = about
                        .push(widget::text::body(short))
                        .push(plain_button(fl!("show-more"), Message::ShowMore(true)));
                }
                Some(_) => {
                    about = about
                        .push(widget::text::body(info.description.trim()))
                        .push(plain_button(fl!("show-less"), Message::ShowMore(false)));
                }
                None => about = about.push(widget::text::body(info.description.trim())),
            }
            if let Some(release) = info.releases.first()
                && let Some(text) = release
                    .description
                    .as_deref()
                    .filter(|x| !x.trim().is_empty())
            {
                about = about
                    .push(widget::space().height(12))
                    .push(widget::text::title4(fl!(
                        "whats-new",
                        version = release.version.as_str()
                    )))
                    .push(widget::text::body(
                        shorten(text, SHORT_TEXT).unwrap_or(text.trim()),
                    ));
            }
            about
        };
        let facts = self.facts(selected);
        if width >= WIDE {
            column = column.push(
                widget::row::with_capacity(2)
                    .push(about.width(Length::FillPortion(3)))
                    .push(widget::container(facts).width(Length::FillPortion(2)))
                    .spacing(48),
            );
        } else {
            column = column.push(about).push(facts);
        }

        if !selected.addons.is_empty() {
            let mut addons = widget::column::with_capacity(selected.addons.len() + 1)
                .spacing(GAP)
                .push(widget::text::title4(fl!("addons")));
            let count = if selected.addons_view_more {
                usize::MAX
            } else {
                4
            };
            for (id, addon) in selected.addons.iter().take(count) {
                addons = addons.push(self.addon_row(selected.backend_name, id, addon));
            }
            if selected.addons.len() > count {
                addons = addons.push(plain_button(
                    fl!("view-more"),
                    Message::SelectedAddonsViewMore(true),
                ));
            }
            column = column.push(addons);
        }
        column.into()
    }

    fn addon_row<'a>(
        &'a self,
        backend_name: BackendName,
        id: &'a AppId,
        info: &'a std::sync::Arc<AppInfo>,
    ) -> Element<'a, Message> {
        let control: Element<_> = if let Some((_, part)) = self.progress_of(backend_name, id) {
            widget::container(bar(part)).width(120).into()
        } else if self.is_waiting(backend_name, id) {
            widget::indeterminate_linear().width(80.0).into()
        } else if self.is_installed(backend_name, id, info) {
            action_button(
                fl!("uninstall"),
                theme::Button::Standard,
                Some(Message::DialogPage(DialogPage::Uninstall(
                    backend_name,
                    id.clone(),
                    info.clone(),
                ))),
            )
        } else {
            action_button(
                fl!("install"),
                theme::Button::Standard,
                Some(Message::Operation(
                    OperationKind::Install,
                    backend_name,
                    id.clone(),
                    info.clone(),
                )),
            )
        };
        widget::row::with_capacity(2)
            .push(
                widget::column::with_capacity(2)
                    .push(widget::text::heading(&info.name))
                    .push(
                        lines(widget::text::body(&info.summary), 2)
                            .class(theme::Text::Custom(faded)),
                    )
                    .width(Length::Fill),
            )
            .push(control)
            .spacing(16)
            .align_y(Alignment::Center)
            .into()
    }

    /// Version, source, license and links
    fn facts<'a>(&'a self, selected: &'a Selected) -> Element<'a, Message> {
        let info = &selected.info;
        let mut column = widget::column::with_capacity(12).spacing(10);
        let mut fact = |name: String, value: Element<'a, Message>| {
            let row = widget::row::with_capacity(2)
                .push(widget::container(note(name)).width(150))
                .push(widget::container(value).width(Length::Fill))
                .spacing(12)
                .align_y(Alignment::Center);
            let old = std::mem::replace(&mut column, widget::column::with_capacity(0));
            column = old.push(row);
        };
        if let Some(release) = info.releases.first() {
            let mut text = release.version.clone();
            if let Some(date) = release
                .timestamp
                .and_then(|x| chrono::DateTime::from_timestamp(x, 0))
            {
                text = format!("{text} ({})", date.format("%Y-%m-%d"));
            }
            fact(fl!("latest-version"), widget::text::body(text).into());
        }
        if selected.sources.len() > 1 {
            let current = selected.sources.iter().position(|x| {
                x.backend_name == selected.backend_name && x.source_id == info.source_id
            });
            fact(
                fl!("source"),
                widget::dropdown(&selected.sources, current, Message::SelectedSource).into(),
            );
        } else {
            fact(
                fl!("source"),
                widget::text::body(info.source_name.trim_end_matches(" (system)")).into(),
            );
        }
        if info.monthly_downloads > 0 {
            fact(
                fl!("downloads-month"),
                widget::text::body(info.monthly_downloads.to_string()).into(),
            );
        }
        if let Some(license) = &info.license_opt {
            let text = if license.starts_with("LicenseRef-proprietary") {
                fl!("proprietary")
            } else {
                license.clone()
            };
            fact(fl!("license"), widget::text::body(text).into());
        }
        for url in &info.urls {
            let (name, url) = match url {
                AppUrl::Homepage(url) => (fl!("homepage"), url),
                AppUrl::Help(url) => (fl!("help"), url),
                AppUrl::BugTracker(url) => (fl!("bug-tracker"), url),
                AppUrl::Donation(url) => (fl!("donation"), url),
                _ => continue,
            };
            column = column.push(
                widget::row::with_capacity(2)
                    .push(widget::text::body(name))
                    .push(symbol("adw-external-link-symbolic", 16))
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .apply(widget::container)
                    .center_y(Length::Fill)
                    .apply(widget::button::custom)
                    .height(TOUCH)
                    .padding([0, 12])
                    .class(button_class(Look::Plain))
                    .on_press(Message::LaunchUrl(url.clone()))
                    .apply(widget::container)
                    // Line the text up with the facts
                    .padding([0, 0, 0, 0]),
            );
        }
        column.into()
    }

    fn size_text(&self, id: &str, app: u64) -> String {
        match self.data_sizes.get(id) {
            // Every application leaves a few empty files
            Some(data) if *data > 1_000_000 => fl!(
                "app-and-data",
                app = format_size(app),
                data = format_size(*data)
            ),
            _ => fl!("only-app", app = format_size(app)),
        }
    }

    fn installed_page(&self, width: f32, height: f32) -> Element<'_, Message> {
        let Some(results) = &self.installed_results else {
            return loading_page(height);
        };
        let mut column = widget::column::with_capacity(4).spacing(20);
        column = column.push(self.storage_card());

        let size_of = |result: &SearchResult| {
            self.usage
                .get(&result.backend_name)
                .and_then(|x| x.apps.get(result.id.normalized()))
                .copied()
                .unwrap_or(0)
        };
        let list = results
            .iter()
            .enumerate()
            .filter(|(_, x)| !x.id.is_system() && x.info.kind == AppKind::DesktopApplication)
            .map(|(i, x)| {
                let data = self.data_sizes.get(x.id.normalized()).copied().unwrap_or(0);
                ((i, x), size_of(x), data)
            })
            .collect::<Vec<_>>();
        if list.is_empty() {
            return column
                .push(message_page(
                    fl!("no-installed-applications"),
                    None,
                    (height - 200.0).max(80.0),
                ))
                .into();
        }
        let (cols, card_width) = columns(width);
        let (cols, card_width) = if cols > 2 {
            // Rows with buttons need more room than cards
            (2, (width - f32::from(GAP)) / 2.0)
        } else {
            (1.max(cols - 1), if cols > 1 { width } else { card_width })
        };
        let rows = by_size(list)
            .into_iter()
            .map(|((i, result), app, _)| {
                let text = widget::column::with_capacity(2)
                    .spacing(2)
                    .width(Length::Fill)
                    .push(lines(widget::text::heading(&result.info.name), 1))
                    .push(note(if app > 0 {
                        self.size_text(result.id.normalized(), app)
                    } else {
                        String::new()
                    }));
                let mut row = widget::row::with_capacity(4)
                    .push(picture(result.icon_opt.as_ref(), 48))
                    .push(text)
                    .spacing(GAP)
                    .align_y(Alignment::Center)
                    .height(Length::Fill);
                if let Some((_, part)) = self.progress_of(result.backend_name, &result.id) {
                    row = row.push(widget::container(bar(part)).width(120));
                } else {
                    if let Some(desktop_id) = result.info.desktop_ids.first() {
                        row = row.push(action_button(
                            fl!("open"),
                            theme::Button::Standard,
                            Some(Message::OpenDesktopId(desktop_id.clone())),
                        ));
                    }
                    row = row.push(icon_button(
                        "edit-delete-symbolic",
                        Message::DialogPage(DialogPage::Uninstall(
                            result.backend_name,
                            result.id.clone(),
                            result.info.clone(),
                        )),
                    ));
                }
                row.apply(widget::button::custom)
                    .padding([0, 12, 0, 16])
                    .width(card_width)
                    .height(80)
                    .class(button_class(Look::Card))
                    .on_press(Message::SelectInstalled(i))
                    .into()
            })
            .collect();
        column = column.push(grid(rows, cols));

        // Runtimes, folded because nobody has to care
        let runtimes = self
            .usage
            .values()
            .flat_map(|x| x.runtimes.iter())
            .collect::<Vec<_>>();
        if !runtimes.is_empty() {
            let mut shared = widget::column::with_capacity(runtimes.len() + 1).push(
                widget::row::with_capacity(2)
                    .push(widget::text::title4(fl!("shared-parts")).width(Length::Fill))
                    .push(plain_button(
                        if self.show_more {
                            fl!("show-less")
                        } else {
                            fl!("show-more")
                        },
                        Message::ShowMore(!self.show_more),
                    ))
                    .align_y(Alignment::Center),
            );
            if self.show_more {
                for (ref_, size, _) in runtimes {
                    let mut parts = ref_.split('/').skip(1);
                    let name = parts.next().unwrap_or(ref_);
                    let version = parts.nth(1).unwrap_or_default();
                    shared = shared.push(
                        widget::row::with_capacity(2)
                            .push(
                                lines(widget::text::body(format!("{name} {version}")), 1)
                                    .width(Length::Fill),
                            )
                            .push(note(format_size(*size)))
                            .spacing(16)
                            .height(36)
                            .align_y(Alignment::Center),
                    );
                }
            }
            column = column.push(shared);
        }
        column.into()
    }

    fn storage_card(&self) -> Element<'_, Message> {
        let apps: u64 = self.usage.values().flat_map(|x| x.apps.values()).sum();
        let shared: u64 = self.usage.values().map(|x| x.shared()).sum();
        let unused: u64 = self.usage.values().map(|x| x.unused()).sum();
        let data: u64 = self.data_sizes.values().sum();
        let mut column = widget::column::with_capacity(4).spacing(GAP);
        if let Some(space) = self.space {
            column = column
                .push(
                    widget::row::with_capacity(2)
                        .push(widget::text::title4(fl!("storage")).width(Length::Fill))
                        .push(widget::text::body(fl!(
                            "space-free-of",
                            free = format_size(space.free),
                            total = format_size(space.total)
                        )))
                        .align_y(Alignment::Center),
                )
                .push(bar(space.used_part()));
            if space.is_tight() {
                column = column.push(warning(fl!("space-low"), None));
            }
        }
        let notes = vec![
            note(fl!("apps-size", size = format_size(apps))),
            note(fl!("runtimes-size", size = format_size(shared))),
            note(fl!("data-size", size = format_size(data))),
        ];
        let row: Element<_> = if self.is_narrow() {
            widget::flex_row(notes)
                .column_spacing(24)
                .row_spacing(4)
                .into()
        } else {
            widget::row::with_children(notes)
                .spacing(24)
                .align_y(Alignment::Center)
                .into()
        };
        let removing = self
            .pending_operations
            .values()
            .any(|(op, _)| op.kind == OperationKind::RemoveUnused);
        if unused > 0 && !removing {
            let button = action_button(
                fl!("remove-unused", size = format_size(unused)),
                theme::Button::Standard,
                Some(Message::RemoveUnused),
            );
            if self.size.get().is_some_and(|x| x.width >= WIDE) {
                column = column.push(
                    widget::row::with_capacity(3)
                        .push(row)
                        .push(widget::space::horizontal())
                        .push(button)
                        .align_y(Alignment::Center),
                );
            } else {
                column = column.push(row).push(button);
            }
        } else {
            column = column.push(row);
        }
        widget::container(column)
            .padding(20)
            .width(Length::Fill)
            .class(theme::Container::Card)
            .into()
    }

    fn updates_page(&self, height: f32) -> Element<'_, Message> {
        let check = || {
            action_button(
                fl!("check-for-updates"),
                theme::Button::Standard,
                (!self.fetching_backends).then_some(Message::CheckUpdates),
            )
        };
        let Some(updates) = &self.updates else {
            return loading_page(height);
        };
        let failed = !self.updates_failed.is_empty();
        if updates.is_empty() {
            let text = if failed {
                fl!("updates-failed")
            } else {
                fl!("up-to-date")
            };
            return message_page(text, Some(check()), height);
        }
        let busy = self
            .pending_operations
            .values()
            .any(|(op, _)| op.kind == OperationKind::Update);
        let title = widget::text::title2(fl!("updates-count", count = updates.len()));
        let update_all = action_button(
            fl!("update-all"),
            theme::Button::Suggested,
            (!busy).then_some(Message::UpdateAll),
        );
        let mut column = widget::column::with_capacity(updates.len() + 3).spacing(GAP);
        column = if self.is_narrow() {
            column
                .push(title)
                .push(widget::flex_row(vec![update_all, check()]).spacing(GAP))
        } else {
            column.push(
                widget::row::with_capacity(3)
                    .push(title.width(Length::Fill))
                    .push(check())
                    .push(update_all)
                    .spacing(GAP)
                    .align_y(Alignment::Center),
            )
        };
        if failed {
            column = column.push(warning(fl!("updates-failed"), None));
        }
        for (i, (backend_name, package)) in updates.iter().enumerate() {
            let info = &package.info;
            let detail = if package.id.is_system() {
                fl!("shared-parts-updates", count = info.flatpak_refs.len())
            } else {
                match (package.version.as_str(), info.version()) {
                    (old, new) if !old.is_empty() && !new.is_empty() && old != new => {
                        format!("{old} → {new}")
                    }
                    (_, new) => new.to_string(),
                }
            };
            let name = if package.id.is_system() {
                fl!("shared-parts")
            } else {
                info.name.clone()
            };
            let mut row = widget::row::with_capacity(4)
                .push(picture(Some(&package.icon), 48))
                .push(
                    widget::column::with_capacity(2)
                        .spacing(2)
                        .width(Length::Fill)
                        .push(lines(widget::text::heading(name), 1))
                        .push(note(detail)),
                )
                .spacing(GAP)
                .align_y(Alignment::Center)
                .height(Length::Fill);
            if let Some((_, part)) = self.progress_of(*backend_name, &package.id) {
                row = row.push(widget::container(bar(part)).width(160));
            } else if self.is_waiting(*backend_name, &package.id) {
                row = row.push(widget::indeterminate_linear().width(80.0));
            } else {
                row = row
                    .push(icon_button(
                        "help-info-symbolic",
                        Message::ToggleContextPage(ContextPage::ReleaseNotes(i, info.name.clone())),
                    ))
                    .push(action_button(
                        fl!("update"),
                        theme::Button::Standard,
                        Some(Message::Operation(
                            OperationKind::Update,
                            *backend_name,
                            package.id.clone(),
                            info.clone(),
                        )),
                    ));
            }
            column = column.push(
                row.apply(widget::button::custom)
                    .padding([0, 12, 0, 16])
                    .width(Length::Fill)
                    .height(80)
                    .class(button_class(Look::Card))
                    .on_press_maybe((!package.id.is_system()).then_some(Message::SelectUpdates(i))),
            );
        }
        column.into()
    }

    /// One line with what is going on, visible on all pages
    pub fn tablet_footer(&self) -> Option<Element<'_, Message>> {
        let (id, (op, part)) = self.pending_operations.iter().next()?;
        // The page of the application shows the same
        if self.pending_operations.len() == 1
            && self.selected_opt.as_ref().is_some_and(|x| {
                op.package_ids.len() == 1
                    && op.package_ids[0] == x.id
                    && op.backend_name == x.backend_name
            })
        {
            return None;
        }
        let name = op.infos.first().map_or("", |x| x.name.as_str());
        let mut text = match &op.kind {
            OperationKind::Install => fl!("installing-app", name = name),
            OperationKind::Uninstall { .. } => fl!("removing-app", name = name),
            OperationKind::Update if op.infos.len() > 1 => {
                fl!("updating-apps", count = op.infos.len())
            }
            OperationKind::Update => fl!("updating-app", name = name),
            OperationKind::RemoveUnused => fl!("removing-unused"),
            _ => op.pending_text((*part * 100.0) as i32),
        };
        let more = self.pending_operations.len() - 1;
        if more > 0 {
            text = format!("{text} {}", fl!("and-more", count = more));
        }
        let row = if self.is_narrow() {
            // The bar says as much as the number
            widget::row::with_capacity(3)
                .push(lines(widget::text::body(text), 2).width(Length::Fill))
                .push(widget::container(bar(*part)).width(64))
        } else {
            widget::row::with_capacity(4)
                .push(widget::text::body(text))
                .push(bar(*part))
                .push(widget::text::body(format!("{:.0} %", part * 100.0)))
        };
        Some(
            row.push(action_button(
                fl!("cancel"),
                theme::Button::Standard,
                Some(Message::CancelOperation(*id)),
            ))
            .spacing(16)
            .align_y(Alignment::Center)
            .apply(widget::container)
            .padding([8, 16])
            .class(theme::Container::Card)
            .into(),
        )
    }
}

fn plain_button<'a>(text: String, message: Message) -> Element<'a, Message> {
    widget::text::body(text)
        .class(theme::Text::Accent)
        .apply(widget::container)
        .center_y(Length::Fill)
        .apply(widget::button::custom)
        .height(TOUCH)
        .padding([0, 12])
        .class(button_class(Look::Plain))
        .on_press(message)
        .into()
}

fn warning<'a>(text: String, space: Option<Space>) -> Element<'a, Message> {
    let text = match space {
        Some(space) => format!(
            "{text} {}",
            fl!("space-free", free = format_size(space.free))
        ),
        None => text,
    };
    widget::row::with_capacity(2)
        .push(
            symbol("dialog-warning-symbolic", 16).class(theme::Svg::custom(|theme| {
                cosmic::iced::widget::svg::Style {
                    color: Some(theme.cosmic().warning_color().into()),
                }
            })),
        )
        .push(widget::text::body(text))
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
}

fn message_page<'a>(
    text: String,
    button: Option<Element<'a, Message>>,
    height: f32,
) -> Element<'a, Message> {
    widget::column::with_capacity(2)
        .push(widget::text::title4(text))
        .push_maybe(button)
        .spacing(16)
        .align_x(Alignment::Center)
        .apply(widget::container)
        .center_x(Length::Fill)
        .center_y(height)
        .into()
}

fn loading_page<'a>(height: f32) -> Element<'a, Message> {
    widget::indeterminate_linear()
        .width(120.0)
        .apply(widget::container)
        .center_x(Length::Fill)
        .center_y(height)
        .into()
}

fn hidden_horizontal() -> scrollable::Direction {
    scrollable::Direction::Horizontal(scrollable::Scrollbar::hidden())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_to_four_columns_on_a_tablet() {
        assert_eq!(columns(1280.0 - 48.0).0, 3);
        assert_eq!(columns(800.0 - 48.0).0, 2);
        assert_eq!(columns(300.0).0, 1);
        assert_eq!(columns(5000.0).0, 4);
        let (cols, card) = columns(1232.0);
        assert!(cols as f32 * card + (cols - 1) as f32 * f32::from(GAP) <= 1232.0);
    }

    #[test]
    fn long_texts_end_at_a_line_or_word() {
        assert_eq!(shorten("short", 10), None);
        assert_eq!(shorten("one two three", 9), Some("one two"));
        assert_eq!(shorten("first line\nsecond line", 15), Some("first line"));
        // No panic inside of a character
        assert_eq!(shorten("äöüäöüäöü", 4), Some("äöüä"));
    }

    #[test]
    fn reads_the_offset_of_its_scrollable_only() {
        struct Fake;
        impl operation::Scrollable for Fake {
            fn snap_to(&mut self, _: scrollable::RelativeOffset<Option<f32>>) {}
            fn scroll_to(&mut self, _: AbsoluteOffset<Option<f32>>) {}
            fn scroll_by(&mut self, _: AbsoluteOffset, _: Rectangle, _: Rectangle) {}
        }
        use operation::Operation;
        let mut read = ReadOffset {
            id: widget::Id::new("page"),
            offset: None,
        };
        let area = Rectangle::with_size(Size::new(10.0, 10.0));
        let other = widget::Id::new("strip");
        read.scrollable(Some(&other), area, area, Vector::new(7.0, 0.0), &mut Fake);
        read.scrollable(None, area, area, Vector::new(7.0, 0.0), &mut Fake);
        assert!(matches!(read.finish(), operation::Outcome::None));
        let page = widget::Id::new("page");
        read.scrollable(Some(&page), area, area, Vector::new(0.0, 120.0), &mut Fake);
        match read.finish() {
            operation::Outcome::Some(offset) => assert_eq!(offset.y, 120.0),
            _ => panic!("no offset"),
        }
    }

    #[test]
    fn back_gesture() {
        assert!(is_back(&Key::Named(Named::ArrowLeft), Modifiers::ALT));
        assert!(!is_back(&Key::Named(Named::ArrowLeft), Modifiers::empty()));
        assert!(!is_back(
            &Key::Named(Named::ArrowLeft),
            Modifiers::ALT | Modifiers::SHIFT
        ));
    }

    #[test]
    fn largest_first() {
        let list = by_size(vec![("a", 1, 0), ("b", 1, 9), ("c", 5, 0)]);
        assert_eq!(
            list.iter().map(|x| x.0).collect::<Vec<_>>(),
            ["b", "c", "a"]
        );
    }

    #[test]
    fn picks_are_unique() {
        let mut picks = ExplorePage::tablet()
            .iter()
            .flat_map(|x| x.picks())
            .collect::<Vec<_>>();
        let count = picks.len();
        picks.sort();
        picks.dedup();
        assert_eq!(picks.len(), count);
        assert!(picks.iter().all(|x| !x.starts_with("org.gnome.")));
    }
}
