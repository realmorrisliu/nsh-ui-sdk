use super::*;

type MenuItemsProvider = Arc<dyn Fn() -> Vec<MenuItem> + Send + Sync>;

/// 2D rectangle in logical points used for menu anchor and viewport clamping.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl MenuRect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn point(x: f64, y: f64) -> Self {
        Self {
            x,
            y,
            width: 0.0,
            height: 0.0,
        }
    }
}

/// Preferred placement of a menu relative to its anchor rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuPlacement {
    #[default]
    BottomStart,
    BottomEnd,
    TopStart,
    TopEnd,
    RightStart,
    LeftStart,
}

/// Viewport-clamped menu origin computed by [`clamp_menu_position`] or [`clamp_context_menu_position`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClampedMenuPosition {
    pub x: f64,
    pub y: f64,
    pub flipped_x: bool,
    pub flipped_y: bool,
}

/// Computes a viewport-clamped `(x, y)` origin for a menu of size `(menu_width, menu_height)`
/// anchored to `anchor` inside a viewport of size `(viewport_width, viewport_height)`.
///
/// Automatically flips the menu across the anchor when the preferred side overflows and the
/// opposite side has more space, then clamps to `[margin, viewport - menu - margin]`.
#[allow(clippy::too_many_arguments)]
pub fn clamp_menu_position(
    anchor: MenuRect,
    menu_width: f64,
    menu_height: f64,
    viewport_width: f64,
    viewport_height: f64,
    placement: MenuPlacement,
    offset: f64,
    margin: f64,
) -> ClampedMenuPosition {
    let margin = if margin.is_finite() && margin >= 0.0 {
        margin
    } else {
        0.0
    };
    let offset = if offset.is_finite() { offset } else { 0.0 };
    let mw = menu_width.max(0.0);
    let mh = menu_height.max(0.0);
    let vw = viewport_width.max(0.0);
    let vh = viewport_height.max(0.0);

    let (mut x, mut y) = match placement {
        MenuPlacement::BottomStart => (anchor.x, anchor.y + anchor.height + offset),
        MenuPlacement::BottomEnd => (
            anchor.x + anchor.width - mw,
            anchor.y + anchor.height + offset,
        ),
        MenuPlacement::TopStart => (anchor.x, anchor.y - mh - offset),
        MenuPlacement::TopEnd => (anchor.x + anchor.width - mw, anchor.y - mh - offset),
        MenuPlacement::RightStart => (anchor.x + anchor.width + offset, anchor.y),
        MenuPlacement::LeftStart => (anchor.x - mw - offset, anchor.y),
    };

    let mut flipped_x = false;
    let mut flipped_y = false;

    match placement {
        MenuPlacement::BottomStart | MenuPlacement::BottomEnd => {
            let overflow_bottom = y + mh > vh - margin;
            let alt_y = anchor.y - mh - offset;
            if overflow_bottom && alt_y >= margin {
                y = alt_y;
                flipped_y = true;
            }
        }
        MenuPlacement::TopStart | MenuPlacement::TopEnd => {
            let overflow_top = y < margin;
            let alt_y = anchor.y + anchor.height + offset;
            if overflow_top && alt_y + mh <= vh - margin {
                y = alt_y;
                flipped_y = true;
            }
        }
        MenuPlacement::RightStart => {
            let overflow_right = x + mw > vw - margin;
            let alt_x = anchor.x - mw - offset;
            if overflow_right && alt_x >= margin {
                x = alt_x;
                flipped_x = true;
            }
        }
        MenuPlacement::LeftStart => {
            let overflow_left = x < margin;
            let alt_x = anchor.x + anchor.width + offset;
            if overflow_left && alt_x + mw <= vw - margin {
                x = alt_x;
                flipped_x = true;
            }
        }
    }

    let max_x = (vw - mw - margin).max(margin);
    let max_y = (vh - mh - margin).max(margin);
    x = x.clamp(margin, max_x);
    y = y.clamp(margin, max_y);

    ClampedMenuPosition {
        x,
        y,
        flipped_x,
        flipped_y,
    }
}

/// Computes a viewport-clamped origin for a context menu opened at pointer `(x, y)`.
pub fn clamp_context_menu_position(
    x: f64,
    y: f64,
    menu_width: f64,
    menu_height: f64,
    viewport_width: f64,
    viewport_height: f64,
    margin: f64,
) -> ClampedMenuPosition {
    clamp_menu_position(
        MenuRect::point(x, y),
        menu_width,
        menu_height,
        viewport_width,
        viewport_height,
        MenuPlacement::BottomStart,
        0.0,
        margin,
    )
}

/// Standalone menu item descriptor for [`MenuParts`] and [`ContextMenuParts`].
#[derive(Clone)]
pub struct MenuItem {
    pub key: String,
    pub label: String,
    pub disabled: bool,
    pub destructive: bool,
    pub shortcut: Option<String>,
    pub confirm: Option<String>,
    on_select: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
}

impl MenuItem {
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            disabled: false,
            destructive: false,
            shortcut: None,
            confirm: None,
            on_select: None,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    pub fn confirm(mut self, prompt: impl Into<String>) -> Self {
        self.confirm = Some(prompt.into());
        self
    }

    pub fn on_select<F, R>(mut self, f: F) -> Self
    where
        F: Fn() -> R + Send + Sync + 'static,
        R: IntoSetResult,
    {
        self.on_select = Some(Arc::new(move || f().into_set_result()));
        self
    }

    fn to_agent_item(&self) -> AgentItem {
        let mut item = AgentItem::new(self.key.clone(), self.label.clone());
        if self.disabled {
            item.disabled = Some(true);
        }
        item
    }
}

/// Configuration for [`use_menu_parts`].
#[derive(Clone)]
pub struct MenuPartsConfig {
    pub id: String,
    pub label: String,
    pub component: String,
    pub close_on_select: bool,
    pub close_on_escape: bool,
    pub close_on_outside_click: bool,
    section: Option<String>,
    reveal_by: Option<(String, Value)>,
    open_signal: Option<Signal<bool>>,
    get_open: BoolGetter,
    on_set_open: BoolSetter,
    items: MenuItemsProvider,
    on_select: Option<StringSetter>,
    disabled_fn: Option<BoolPredicate>,
}

impl MenuPartsConfig {
    /// Creates a menu config from a getter (`Signal<bool>` or `Fn() -> bool`)
    /// and a setter returning `()` or `Result<(), String>`.
    pub fn new<G, S, R>(
        id: impl Into<String>,
        label: impl Into<String>,
        get_open: G,
        on_set_open: S,
    ) -> Self
    where
        G: IntoBoolGetter,
        S: Fn(bool) -> R + Send + Sync + 'static,
        R: IntoSetResult,
    {
        let (open_signal, get_open) = get_open.into_bool_getter();
        Self {
            id: id.into(),
            label: label.into(),
            component: "menu".to_string(),
            close_on_select: true,
            close_on_escape: true,
            close_on_outside_click: true,
            section: None,
            reveal_by: None,
            open_signal,
            get_open,
            on_set_open: Arc::new(move |next| on_set_open(next).into_set_result()),
            items: Arc::new(Vec::new),
            on_select: None,
            disabled_fn: None,
        }
    }

    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        open: Signal<bool>,
    ) -> Self {
        Self::new(id, label, open, move |next| {
            if open.try_set(next) {
                Ok(())
            } else {
                Err("menu signal disposed".to_string())
            }
        })
    }

    pub fn component(mut self, component: impl Into<String>) -> Self {
        self.component = component.into();
        self
    }

    pub fn items(mut self, items: Vec<MenuItem>) -> Self {
        let items = Arc::new(items);
        self.items = Arc::new(move || (*items).clone());
        self
    }

    pub fn items_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<MenuItem> + Send + Sync + 'static,
    {
        self.items = Arc::new(f);
        self
    }

    pub fn on_select<F, R>(mut self, f: F) -> Self
    where
        F: Fn(&str) -> R + Send + Sync + 'static,
        R: IntoSetResult,
    {
        self.on_select = Some(Arc::new(move |key| f(key).into_set_result()));
        self
    }

    pub fn close_on_select(mut self, close: bool) -> Self {
        self.close_on_select = close;
        self
    }

    pub fn close_on_escape(mut self, close: bool) -> Self {
        self.close_on_escape = close;
        self
    }

    pub fn close_on_outside_click(mut self, close: bool) -> Self {
        self.close_on_outside_click = close;
        self
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = Some(section.into());
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.reveal_by = Some((revealer.into(), value.into()));
        self
    }

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.disabled_fn = Some(Arc::new(f));
        self
    }
}

/// Standalone headless dropdown menu controller with `RovingFocus`,
/// `AgentLayerStack` Escape/outside-click dismiss, and semantic `AgentRegistry` bindings.
#[derive(Clone)]
pub struct MenuParts {
    id: String,
    label: String,
    section: Option<String>,
    handle: Option<AgentControlHandle>,
    roving: RovingFocus,
    open_signal: Signal<bool>,
    derived_signal: bool,
    get_open: BoolGetter,
    on_set_open: BoolSetter,
    items: MenuItemsProvider,
    on_select: Option<StringSetter>,
    disabled_fn: Option<BoolPredicate>,
    close_on_select: bool,
    close_on_outside_click: bool,
    trigger_ref: Arc<Mutex<Option<ElementRef>>>,
    menu_ref: Arc<Mutex<Option<ElementRef>>>,
    test_id_bindings: TestIdBindingSlot,
}

impl MenuParts {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn with_test_id(self, test_id: impl Into<String>) -> Self {
        set_custom_test_id(&self.test_id_bindings, &test_id.into());
        self
    }

    fn effective_test_id(&self) -> String {
        effective_test_id_for(&self.test_id_bindings, &self.id)
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.handle.as_ref()
    }

    pub fn roving(&self) -> &RovingFocus {
        &self.roving
    }

    pub fn items(&self) -> Vec<MenuItem> {
        (self.items)()
    }

    pub fn is_open(&self) -> bool {
        (self.get_open)()
    }

    pub fn set_open(&self, next: bool) -> Result<(), String> {
        if next && self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        let prev = untracked(|| self.is_open());
        with_agent_source(AgentChangeSource::Pointer, || (self.on_set_open)(next))?;
        let after = untracked(|| self.is_open());
        if self.derived_signal {
            let _ = self.open_signal.try_set(after);
        }
        emit_user_diff(&self.handle, "open", Value::Bool(prev), Value::Bool(after));
        Ok(())
    }

    pub fn open(&self) -> Result<(), String> {
        self.set_open(true)
    }

    pub fn close(&self) -> Result<(), String> {
        self.set_open(false)
    }

    pub fn toggle(&self) -> Result<(), String> {
        self.set_open(!untracked(|| self.is_open()))
    }

    /// Selects a menu item by key from UI interaction under `ChangeSource::Pointer`.
    pub fn select(&self, key: &str) -> Result<(), String> {
        if self.disabled_fn.as_ref().is_some_and(|f| f()) {
            return Err("disabled".to_string());
        }
        let items = untracked(|| self.items());
        let Some(matched) = items.iter().find(|item| item.key.eq_ignore_ascii_case(key)) else {
            return Err(format!("invalid-option:{key}"));
        };
        if matched.disabled {
            return Err(format!("disabled-option:{}", matched.key));
        }
        let canonical = matched.key.clone();
        with_agent_source(AgentChangeSource::Pointer, || {
            if let Some(ref cb) = matched.on_select {
                cb()?;
            }
            if let Some(ref cb) = self.on_select {
                cb(&canonical)?;
            }
            Ok::<(), String>(())
        })?;
        if self.close_on_select {
            let _ = self.close();
        }
        Ok(())
    }

    pub fn trigger_ref(&self) -> ElementRef {
        lazy_element_ref(&self.trigger_ref)
    }

    pub fn menu_ref(&self) -> ElementRef {
        lazy_element_ref(&self.menu_ref)
    }

    fn bind_trigger_inner<V: Accessible + Interactive>(
        &self,
        view: V,
        test_id_guard: Option<TestIdBindingGuard>,
    ) -> V {
        let get_open = Arc::clone(&self.get_open);
        let disabled_fn = self.disabled_fn.clone();
        let trigger_ref = self.trigger_ref();
        let menu_ref = self.menu_ref();
        let this = self.clone();
        view.accessible(true)
            .role(AccessibilityRole::Button)
            .label(SharedString::from(self.label.clone()))
            .element_ref(&trigger_ref)
            .accessibility_controls(Some(menu_ref))
            .accessibility_state(move || {
                if let Some(ref g) = test_id_guard {
                    g.mark_mounted();
                }
                AccessibilityState {
                    has_popup: true,
                    expanded: Some(get_open()),
                    disabled: disabled_fn.as_ref().is_some_and(|f| f()),
                    ..Default::default()
                }
            })
            .on_press(move || {
                let _ = this.toggle();
            })
    }

    pub fn bind_trigger<V: Accessible + Interactive>(&self, view: V) -> V {
        self.bind_trigger_inner(view, None)
    }

    pub fn bind_trigger_with_test_id<V: Accessible + Interactive>(&self, view: V) -> V {
        let tid = self.effective_test_id();
        let guard = TestIdBindingGuard::acquire(&self.test_id_bindings, &tid);
        self.bind_trigger_inner(view, Some(guard)).test_id(&tid)
    }

    /// Binds a backdrop/scrim view to dismiss the menu on outside press (if `close_on_outside_click`).
    pub fn bind_backdrop<V: Interactive>(&self, view: V) -> V {
        let allow = self.close_on_outside_click;
        let this = self.clone();
        view.on_press(move || {
            if allow {
                let _ = this.close();
            }
        })
    }

    /// Binds the menu container (`AccessibilityRole::Menu`, vertical orientation, `menu_ref`).
    pub fn bind_menu<V: Accessible>(&self, view: V) -> V {
        let menu_ref = self.menu_ref();
        view.accessible(true)
            .role(AccessibilityRole::Menu)
            .label(SharedString::from(self.label.clone()))
            .element_ref(&menu_ref)
            .accessibility_orientation(Some(Axis::Vertical))
    }

    /// Binds a menu item with `Menuitem` role, `RovingFocus`, keyboard Enter/Space activation,
    /// and `on_press` selection.
    pub fn bind_item<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        let key = key.into();
        let label = label.into();
        let node = element_ref();
        let this_press = self.clone();
        let key_press = key.clone();
        let this_act = self.clone();
        let key_act = key.clone();
        let items_disabled = Arc::clone(&self.items);
        let key_disabled = key.clone();
        let items_state = Arc::clone(&self.items);
        let key_state = key.clone();

        let item_confirm = untracked(|| self.items())
            .into_iter()
            .find(|i| i.key == key)
            .and_then(|i| i.confirm);
        if let Some(prompt) = item_confirm {
            let item_id = format!("{}.item.{key}", self.id);
            let items_dis_agent = Arc::clone(&self.items);
            let menu_dis_agent = self.disabled_fn.clone();
            let key_dis_agent = key.clone();
            let make_runner = |key_run: String| {
                let items_run = Arc::clone(&self.items);
                let menu_dis_run = self.disabled_fn.clone();
                let on_select_run = self.on_select.clone();
                let on_set_open_run = Arc::clone(&self.on_set_open);
                let get_open_run = Arc::clone(&self.get_open);
                let open_sig = self.open_signal;
                let derived = self.derived_signal;
                let close_on_select = self.close_on_select;
                move |_: &[Value]| {
                    if menu_dis_run.as_ref().is_some_and(|f| f()) {
                        return ActionOutcome::Error("disabled".to_string());
                    }
                    let items = untracked(|| (items_run)());
                    let Some(matched) = items.iter().find(|i| i.key == key_run) else {
                        return ActionOutcome::Error(format!("invalid-option:{key_run}"));
                    };
                    if matched.disabled {
                        return ActionOutcome::Error(format!("disabled-option:{}", matched.key));
                    }
                    if let Some(ref item_cb) = matched.on_select
                        && let Err(e) = item_cb()
                    {
                        return ActionOutcome::Error(e);
                    }
                    if let Some(ref cb) = on_select_run
                        && let Err(e) = cb(&matched.key)
                    {
                        return ActionOutcome::Error(e);
                    }
                    if close_on_select {
                        let _ = (on_set_open_run)(false);
                        if derived {
                            let _ = open_sig.try_set(untracked(|| (get_open_run)()));
                        }
                    }
                    ActionOutcome::Ok
                }
            };
            let desc = ComponentDescriptor::new("menu-item")
                .id(item_id)
                .label(label.to_string())
                .confirm(prompt)
                .disabled_fn(move || {
                    if menu_dis_agent.as_ref().is_some_and(|f| f()) {
                        return true;
                    }
                    untracked(|| (items_dis_agent)())
                        .iter()
                        .find(|i| i.key == key_dis_agent)
                        .is_some_and(|i| i.disabled)
                })
                .action("press", make_runner(key.clone()))
                .action("select", make_runner(key.clone()));
            let item_scope = scope_for(
                self.section.as_deref(),
                Some(&(self.id.clone(), Value::Bool(true))),
            );
            let _ = with_agent_scope(item_scope, || register_control(desc));
        }

        let menu_dis_roving = self.disabled_fn.clone();
        let menu_dis_state = self.disabled_fn.clone();
        let member = self.roving.register(
            key,
            node,
            RovingItemOptions::new()
                .disabled(move || {
                    if menu_dis_roving.as_ref().is_some_and(|f| f()) {
                        return true;
                    }
                    items_disabled()
                        .iter()
                        .find(|i| i.key == key_disabled)
                        .is_some_and(|i| i.disabled)
                })
                .on_activate(move || {
                    let _ = this_act.select(&key_act);
                }),
        );

        let bound = view
            .accessible(true)
            .role(AccessibilityRole::Menuitem)
            .label(label)
            .accessibility_state(move || {
                let disabled = menu_dis_state.as_ref().is_some_and(|f| f())
                    || items_state()
                        .iter()
                        .find(|i| i.key == key_state)
                        .is_some_and(|i| i.disabled);
                AccessibilityState {
                    disabled,
                    ..Default::default()
                }
            })
            .on_press(move || {
                let _ = this_press.select(&key_press);
            });

        member.bind(bound)
    }

    pub fn bind_item_with_test_id<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        let key = key.into();
        let tid = format!("{}.{key}", self.effective_test_id());
        self.bind_item(view, key, label).test_id(&tid)
    }
}

/// Mounts a standalone [`MenuParts`] controller on the ambient `AgentRegistry`,
/// active [`crate::AgentLayerStack`], and `PartsStore`.
pub fn use_menu_parts(config: MenuPartsConfig) -> MenuParts {
    let get = Arc::clone(&config.get_open);
    let set = Arc::clone(&config.on_set_open);
    let items_provider = Arc::clone(&config.items);
    let on_select = config.on_select.clone();
    let disabled_fn = config.disabled_fn.clone();
    let close_on_select = config.close_on_select;
    let close_on_escape = config.close_on_escape;
    let close_on_outside_click = config.close_on_outside_click;
    let (open_signal, derived_signal) = resolve_open_signal(config.open_signal, &get);
    let test_id_bindings = new_test_id_slot();

    let state_get = Arc::clone(&get);
    let state_dis = disabled_fn.clone();
    let items_desc = Arc::clone(&items_provider);
    let open_set = Arc::clone(&set);
    let open_get = Arc::clone(&get);
    let open_dis = disabled_fn.clone();
    let close_set = Arc::clone(&set);
    let close_get = Arc::clone(&get);
    let set_open_cb = Arc::clone(&set);
    let set_open_get = Arc::clone(&get);
    let set_open_dis = disabled_fn.clone();
    let tog_get = Arc::clone(&get);
    let tog_set = Arc::clone(&set);
    let tog_after = Arc::clone(&get);
    let tog_dis = disabled_fn.clone();
    let sel_items = Arc::clone(&items_provider);
    let sel_cb = on_select.clone();
    let sel_close = Arc::clone(&set);
    let sel_after = Arc::clone(&get);

    let desc = ComponentDescriptor::new(config.component)
        .id(config.id.clone())
        .label(config.label.clone())
        .reveals(true)
        .closed(true)
        .auto_observe(true)
        .controlled_keys(["open"])
        .test_id_fn(test_id_provider(&test_id_bindings))
        .items_fn(move || {
            untracked(|| (items_desc)())
                .iter()
                .map(MenuItem::to_agent_item)
                .collect()
        })
        .state_fn(move || {
            let mut map = BTreeMap::new();
            map.insert("open".to_string(), Value::Bool(untracked(|| (state_get)())));
            if let Some(ref df) = state_dis {
                map.insert("disabled".to_string(), Value::Bool(df()));
            }
            map
        })
        .action("open", move |_| {
            if open_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let res = outcome_from_result((open_set)(true));
            if derived_signal {
                let _ = open_signal.try_set(untracked(|| (open_get)()));
            }
            res
        })
        .action("close", move |_| {
            let res = outcome_from_result((close_set)(false));
            if derived_signal {
                let _ = open_signal.try_set(untracked(|| (close_get)()));
            }
            res
        })
        .action("setOpen", move |args| {
            let Some(next) = args.first().and_then(Value::as_bool) else {
                return ActionOutcome::Error("expected boolean open state".to_string());
            };
            if next && set_open_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let res = outcome_from_result((set_open_cb)(next));
            if derived_signal {
                let _ = open_signal.try_set(untracked(|| (set_open_get)()));
            }
            res
        })
        .action("toggle", move |_| {
            let next = !untracked(|| (tog_get)());
            if next && tog_dis.as_ref().is_some_and(|f| f()) {
                return ActionOutcome::Error("disabled".to_string());
            }
            let res = outcome_from_result((tog_set)(next));
            if derived_signal {
                let _ = open_signal.try_set(untracked(|| (tog_after)()));
            }
            res
        })
        .action("select", move |args| {
            let Some(key) = args.first().and_then(Value::as_str) else {
                return ActionOutcome::Error("expected string menu item key".to_string());
            };
            let items = untracked(|| (sel_items)());
            let Some(matched) = items.iter().find(|i| i.key.eq_ignore_ascii_case(key)) else {
                return ActionOutcome::Error(format!("invalid-option:{key}"));
            };
            if matched.disabled {
                return ActionOutcome::Error(format!("disabled-option:{}", matched.key));
            }
            if matched.confirm.is_some() {
                return ActionOutcome::Error(
                    "confirmed menu items must be invoked through the menu-item control"
                        .to_string(),
                );
            }
            if let Some(ref item_cb) = matched.on_select
                && let Err(e) = item_cb()
            {
                return ActionOutcome::Error(e);
            }
            if let Some(ref cb) = sel_cb
                && let Err(e) = cb(&matched.key)
            {
                return ActionOutcome::Error(e);
            }
            if close_on_select {
                let _ = (sel_close)(false);
                if derived_signal {
                    let _ = open_signal.try_set(untracked(|| (sel_after)()));
                }
            }
            ActionOutcome::Ok
        });

    let scope = scope_for(config.section.as_deref(), config.reveal_by.as_ref());
    let handle = with_agent_scope(scope, || register_control(desc));

    let initial_items = untracked(|| (items_provider)());
    if initial_items.iter().any(|i| i.confirm.is_some()) {
        let item_scope = scope_for(
            config.section.as_deref(),
            Some(&(config.id.clone(), Value::Bool(true))),
        );
        with_agent_scope(item_scope, || {
            for item in &initial_items {
                if let Some(ref prompt) = item.confirm {
                    let stub = OffPageDescriptor::new("menu-item")
                        .id(format!("{}.item.{}", config.id, item.key))
                        .label(item.label.clone())
                        .confirm(prompt.clone());
                    let _ = crate::agent::declare_agent_off_page(stub);
                }
            }
        });
    }

    if let Some(layers) = crate::behaviors::use_layer_stack() {
        let dismissible = close_on_escape || close_on_outside_click;
        let dismiss_set = Arc::clone(&set);
        let layer_get = Arc::clone(&get);
        let dismiss_get = Arc::clone(&get);
        layers.register_layer_with_getter(
            config.id.clone(),
            move || layer_get(),
            dismissible,
            move |reason: nsh_ui_behaviors::LayerDismissReason| {
                let allow = match reason {
                    nsh_ui_behaviors::LayerDismissReason::EscapeKey => close_on_escape,
                    nsh_ui_behaviors::LayerDismissReason::PressOutside => close_on_outside_click,
                };
                if allow {
                    let _ = dismiss_set(false);
                    if derived_signal {
                        let _ = open_signal.try_set(untracked(|| (dismiss_get)()));
                    }
                }
            },
        );
    }

    let roving = RovingFocus::new(
        RovingFocusOptions::new()
            .orientation(RovingOrientation::Vertical)
            .looping(true)
            .activation(RovingActivation::Manual),
    );
    provide_roving_focus(roving.clone());

    let parts = MenuParts {
        id: config.id.clone(),
        label: config.label,
        section: config.section,
        handle,
        roving,
        open_signal,
        derived_signal,
        get_open: get,
        on_set_open: set,
        items: items_provider,
        on_select,
        disabled_fn,
        close_on_select,
        close_on_outside_click,
        trigger_ref: Arc::new(Mutex::new(None)),
        menu_ref: Arc::new(Mutex::new(None)),
        test_id_bindings,
    };
    register_part_handle(&config.id, parts.clone());
    parts
}

/// Configuration for [`use_context_menu_parts`].
#[derive(Clone)]
pub struct ContextMenuPartsConfig {
    menu: MenuPartsConfig,
}

impl ContextMenuPartsConfig {
    pub fn new<G, S, R>(
        id: impl Into<String>,
        label: impl Into<String>,
        get_open: G,
        on_set_open: S,
    ) -> Self
    where
        G: IntoBoolGetter,
        S: Fn(bool) -> R + Send + Sync + 'static,
        R: IntoSetResult,
    {
        Self {
            menu: MenuPartsConfig::new(id, label, get_open, on_set_open).component("context-menu"),
        }
    }

    pub fn from_signal(
        id: impl Into<String>,
        label: impl Into<String>,
        open: Signal<bool>,
    ) -> Self {
        Self {
            menu: MenuPartsConfig::from_signal(id, label, open).component("context-menu"),
        }
    }

    pub fn items(mut self, items: Vec<MenuItem>) -> Self {
        self.menu = self.menu.items(items);
        self
    }

    pub fn items_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Vec<MenuItem> + Send + Sync + 'static,
    {
        self.menu = self.menu.items_fn(f);
        self
    }

    pub fn on_select<F, R>(mut self, f: F) -> Self
    where
        F: Fn(&str) -> R + Send + Sync + 'static,
        R: IntoSetResult,
    {
        self.menu = self.menu.on_select(f);
        self
    }

    pub fn close_on_select(mut self, close: bool) -> Self {
        self.menu = self.menu.close_on_select(close);
        self
    }

    pub fn close_on_escape(mut self, close: bool) -> Self {
        self.menu = self.menu.close_on_escape(close);
        self
    }

    pub fn close_on_outside_click(mut self, close: bool) -> Self {
        self.menu = self.menu.close_on_outside_click(close);
        self
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.menu = self.menu.section(section);
        self
    }

    pub fn reveal_by(mut self, revealer: impl Into<String>, value: impl Into<Value>) -> Self {
        self.menu = self.menu.reveal_by(revealer, value);
        self
    }

    pub fn disabled_fn<F>(mut self, f: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.menu = self.menu.disabled_fn(f);
        self
    }
}

/// Standalone headless context menu controller anchored at pointer `(x, y)` coordinates,
/// with automatic viewport clamping and `AgentLayerStack` dismiss.
#[derive(Clone)]
pub struct ContextMenuParts {
    menu: MenuParts,
    anchor: Signal<Option<(f64, f64)>>,
}

impl ContextMenuParts {
    pub fn id(&self) -> &str {
        self.menu.id()
    }

    pub fn handle(&self) -> Option<&AgentControlHandle> {
        self.menu.handle()
    }

    pub fn menu(&self) -> &MenuParts {
        &self.menu
    }

    pub fn is_open(&self) -> bool {
        self.menu.is_open()
    }

    pub fn anchor_point(&self) -> Option<(f64, f64)> {
        self.anchor.try_get().flatten()
    }

    /// Opens the context menu at pointer coordinates `(x, y)`.
    pub fn open_at(&self, x: f64, y: f64) -> Result<(), String> {
        let _ = self.anchor.try_set(Some((x, y)));
        self.menu.open()
    }

    pub fn close(&self) -> Result<(), String> {
        let _ = self.anchor.try_set(None);
        self.menu.close()
    }

    pub fn select(&self, key: &str) -> Result<(), String> {
        self.menu.select(key)
    }

    /// Computes the viewport-clamped position for the context menu from its current anchor point.
    pub fn clamped_position(
        &self,
        menu_width: f64,
        menu_height: f64,
        viewport_width: f64,
        viewport_height: f64,
        margin: f64,
    ) -> Option<ClampedMenuPosition> {
        let (x, y) = self.anchor_point()?;
        Some(clamp_context_menu_position(
            x,
            y,
            menu_width,
            menu_height,
            viewport_width,
            viewport_height,
            margin,
        ))
    }

    pub fn bind_backdrop<V: Interactive>(&self, view: V) -> V {
        self.menu.bind_backdrop(view)
    }

    pub fn bind_menu<V: Accessible>(&self, view: V) -> V {
        self.menu.bind_menu(view)
    }

    pub fn bind_item<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        self.menu.bind_item(view, key, label)
    }

    pub fn bind_item_with_test_id<V: Accessible + Interactive>(
        &self,
        view: V,
        key: impl Into<String>,
        label: impl Into<SharedString>,
    ) -> V {
        self.menu.bind_item_with_test_id(view, key, label)
    }
}

/// Mounts a standalone [`ContextMenuParts`] controller on the ambient `AgentRegistry`,
/// active [`crate::AgentLayerStack`], and `PartsStore`.
pub fn use_context_menu_parts(config: ContextMenuPartsConfig) -> ContextMenuParts {
    let id = config.menu.id.clone();
    let menu = use_menu_parts(config.menu);
    let parts = ContextMenuParts {
        menu,
        anchor: nsh_core::prelude::signal(None),
    };
    register_part_handle(&id, parts.clone());
    parts
}
