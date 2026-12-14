use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use nsh_core::prelude::{ParentElement, element_ref, signal, view};
use nsh_ui_agent::{AgentItem, AgentStep};
use nsh_ui_behaviors::{LayerDismissReason, ListboxItem, ReorderAxis, ReorderReason};
use serde_json::json;

use crate::parts::*;
use crate::roving::{RovingFocus, RovingFocusOptions, RovingItemOptions};
use crate::testing::{AgentCoreHarness, AgentTestHarness};
use crate::use_layer_stack;

type Slot<T> = Rc<RefCell<Option<T>>>;

#[test]
fn closure_constructors_work_with_option_signal_for_dialog_popover_and_palette() {
    AgentTestHarness::with_setup(
        |_reg| {
            let active_modal = signal(None::<String>);
            let dialog = use_dialog_parts(DialogPartsConfig::new(
                "dlg.opt",
                "Details Dialog",
                move || active_modal.get().is_some(),
                move |open| {
                    if open {
                        active_modal.set(Some("item-1".to_string()));
                    } else {
                        active_modal.set(None);
                    }
                },
            ));

            let active_pop = signal(None::<String>);
            let popover = use_popover_parts(PopoverPartsConfig::new(
                "pop.opt",
                "Posture Popover",
                move || active_pop.get().is_some(),
                move |open| {
                    if open {
                        active_pop.set(Some("posture".to_string()));
                    } else {
                        active_pop.set(None);
                    }
                },
            ));

            let palette_mode = signal(None::<&'static str>);
            let palette = use_command_palette_parts(
                CommandPalettePartsConfig::new(
                    "pal.opt",
                    "Command Palette",
                    move || palette_mode.get().is_some(),
                    move |open| {
                        palette_mode.set(open.then_some("commands"));
                    },
                )
                .items(vec![ListboxItem::new("open", "Open File")]),
            );

            let layers = use_layer_stack().expect("layer stack provided");
            (dialog, popover, palette, active_modal, active_pop, layers)
        },
        |reg, (dialog, popover, palette, active_modal, active_pop, layers)| {
            assert!(!dialog.is_open());
            assert!(!popover.is_open());
            assert!(!palette.is_open());

            dialog.open();
            assert!(dialog.is_open());
            assert_eq!(active_modal.get().as_deref(), Some("item-1"));
            assert_eq!(layers.top_id_untracked().as_deref(), Some("dlg.opt"));

            popover.open().unwrap();
            assert!(popover.is_open());
            assert_eq!(active_pop.get().as_deref(), Some("posture"));
            assert_eq!(layers.top_id_untracked().as_deref(), Some("pop.opt"));

            // Escape dismisses top-most popover first, then dialog.
            layers.dismiss_top(LayerDismissReason::EscapeKey);
            assert!(!popover.is_open());
            assert!(active_pop.get().is_none());
            assert!(dialog.is_open());

            layers.dismiss_top(LayerDismissReason::PressOutside);
            assert!(!dialog.is_open());
            assert!(active_modal.get().is_none());

            // Agent action works on closure-backed palette.
            let res = reg.act(&[AgentStep::new("pal.opt", "open")], None);
            assert!(res[0].ok);
            assert!(palette.is_open());
            layers.dismiss_top(LayerDismissReason::EscapeKey);
            assert!(!palette.is_open());
        },
    );
}

#[test]
fn command_palette_dynamic_items_fn_and_keyboard_navigation() {
    AgentTestHarness::with_setup(
        |_reg| {
            let open = signal(true);
            let show_extra = signal(false);
            let invoked = Arc::new(Mutex::new(Vec::<String>::new()));
            let invoked_cb = Arc::clone(&invoked);

            let palette = use_command_palette_parts(
                CommandPalettePartsConfig::new("pal.dyn", "Dynamic Palette", open, move |next| {
                    open.set(next);
                })
                .items_fn(move || {
                    let mut list = vec![
                        CommandPaletteItem::new("new", "New File")
                            .group("File")
                            .shortcut("Cmd+N"),
                        CommandPaletteItem::new("save", "Save File")
                            .group("File")
                            .shortcut("Cmd+S"),
                    ];
                    if show_extra.get() {
                        list.push(
                            CommandPaletteItem::new("deploy", "Deploy Release")
                                .group("Ops")
                                .shortcut("Cmd+Shift+D"),
                        );
                    }
                    list
                })
                .on_select(move |key| {
                    invoked_cb.lock().unwrap().push(key.to_string());
                }),
            );
            (palette, show_extra, invoked)
        },
        |_reg, (palette, show_extra, invoked)| {
            assert_eq!(palette.filtered_keys(), vec!["new", "save"]);
            assert_eq!(palette.highlighted().as_deref(), Some("new"));

            show_extra.set(true);
            let items = palette.filtered_items();
            assert_eq!(items.len(), 3);
            assert_eq!(items[2].group.as_deref(), Some("Ops"));
            assert_eq!(items[2].shortcut.as_deref(), Some("Cmd+Shift+D"));

            assert!(palette.handle_input_key("ArrowDown"));
            assert_eq!(palette.highlighted().as_deref(), Some("save"));
            assert!(palette.handle_input_key("ArrowDown"));
            assert_eq!(palette.highlighted().as_deref(), Some("deploy"));
            assert!(palette.handle_input_key("ArrowUp"));
            assert_eq!(palette.highlighted().as_deref(), Some("save"));

            assert!(palette.handle_input_key("Enter"));
            assert_eq!(*invoked.lock().unwrap(), vec!["save".to_string()]);
            assert!(!palette.is_open());

            palette.open().unwrap();
            assert!(palette.handle_input_key("Escape"));
            assert!(!palette.is_open());
        },
    );
}

#[test]
fn combobox_handle_input_key_navigates_selects_and_closes() {
    let slot: Slot<(ComboboxParts, Signal<Option<String>>)> = Rc::new(RefCell::new(None));
    let slot_w = Rc::clone(&slot);
    let mut harness = AgentCoreHarness::mount(move || {
        let open = signal(false);
        let query = signal(String::new());
        let selected = signal(None::<String>);
        let combo = use_combobox_parts(
            ComboboxPartsConfig::new(
                "cb.keys",
                "Model Picker",
                vec![
                    AgentItem::new("gpt", "GPT-5"),
                    AgentItem::new("gemini", "Gemini 3"),
                ],
                move || selected.get(),
                move |k| {
                    selected.set(Some(k.to_string()));
                    Ok(())
                },
            )
            .open_fn(move || open.get())
            .on_open_change(move |v| {
                open.set(v);
                Ok(())
            })
            .query_fn(move || query.get())
            .on_query_change(move |q| {
                query.set(q.to_string());
                Ok(())
            }),
        );
        let list = combo.bind_list(
            view()
                .child(combo.bind_option(view(), "gpt", "GPT-5"))
                .child(combo.bind_option(view(), "gemini", "Gemini 3")),
        );
        *slot_w.borrow_mut() = Some((combo, selected));
        list
    });

    harness.with_agent(move |_reg| {
        let (combo, selected) = slot.borrow().clone().unwrap();
        combo.set_query("gem").unwrap();
        assert_eq!(combo.query(), "gem");

        // Enter while popup is closed must not select an invisible option.
        assert!(!combo.is_open());
        assert!(!combo.handle_input_key("Enter"));
        assert_eq!(selected.get(), None);

        // ArrowDown opens popup and moves highlight.
        assert!(combo.handle_input_key("ArrowDown"));
        assert!(combo.is_open());
        assert_eq!(combo.highlighted().as_deref(), Some("gemini"));

        assert!(combo.handle_input_key("Enter"));
        assert_eq!(selected.get().as_deref(), Some("gemini"));

        assert!(combo.handle_input_key("Escape"));
        assert!(!combo.is_open());

        // Enter after Escape dismissal must also be ignored while closed.
        selected.set(None);
        assert!(!combo.handle_input_key("Enter"));
        assert_eq!(selected.get(), None);
    });
}

#[test]
fn roving_member_handle_key_activates_on_enter_and_space() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_cb = Arc::clone(&hits);
    let slot: Rc<RefCell<Option<crate::roving::RovingMember>>> = Rc::new(RefCell::new(None));
    let slot_w = Rc::clone(&slot);
    let mut harness = AgentCoreHarness::mount(move || {
        let group = RovingFocus::new(RovingFocusOptions::new());
        let member = group.register(
            "item-1",
            element_ref(),
            RovingItemOptions::new().on_activate(move || {
                hits_cb.fetch_add(1, Ordering::Relaxed);
            }),
        );
        let bound = member.bind(view());
        *slot_w.borrow_mut() = Some(member);
        bound
    });

    harness.with_agent(move |_reg| {
        let member = slot.borrow().clone().unwrap();
        // Not focused yet -> does not fire.
        assert!(!member.handle_key("Enter"));
        assert_eq!(hits.load(Ordering::Relaxed), 0);

        member.focused();
        assert!(member.handle_key("Enter"));
        assert!(member.handle_key("Space"));
        assert!(!member.handle_key("Escape"));
        assert_eq!(hits.load(Ordering::Relaxed), 2);
    });
}

#[test]
fn button_double_press_window_and_extra_actions() {
    AgentTestHarness::with_setup(
        |_reg| {
            let single_hits = Arc::new(AtomicUsize::new(0));
            let double_hits = Arc::new(AtomicUsize::new(0));
            let reset_hits = Arc::new(AtomicUsize::new(0));

            let s = Arc::clone(&single_hits);
            let d = Arc::clone(&double_hits);
            let r = Arc::clone(&reset_hits);
            let btn = use_button_parts(
                ButtonPartsConfig::new("btn.dbl", "Canvas Node", move || {
                    s.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                })
                .on_double_press(move || {
                    d.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                })
                .action("reset", move |_| {
                    r.fetch_add(1, Ordering::Relaxed);
                    ActionOutcome::Ok
                }),
            );
            (btn, single_hits, double_hits, reset_hits)
        },
        |reg, (btn, single_hits, double_hits, reset_hits)| {
            let t0 = Instant::now();
            btn.press_at(t0).unwrap();
            assert_eq!(single_hits.load(Ordering::Relaxed), 1);
            assert_eq!(double_hits.load(Ordering::Relaxed), 0);

            // Second press within 400ms triggers double-press.
            btn.press_at(t0 + Duration::from_millis(250)).unwrap();
            assert_eq!(single_hits.load(Ordering::Relaxed), 2);
            assert_eq!(double_hits.load(Ordering::Relaxed), 1);

            // Third press immediately after should NOT fire a second double-press.
            btn.press_at(t0 + Duration::from_millis(350)).unwrap();
            assert_eq!(double_hits.load(Ordering::Relaxed), 1);

            // Fourth press after >400ms from third press does not fire double-press.
            btn.press_at(t0 + Duration::from_millis(900)).unwrap();
            assert_eq!(double_hits.load(Ordering::Relaxed), 1);

            // Agent can invoke both `doublePress` and custom `reset` actions.
            assert!(reg.act(&[AgentStep::new("btn.dbl", "doublePress")], None)[0].ok);
            assert_eq!(double_hits.load(Ordering::Relaxed), 2);
            assert!(reg.act(&[AgentStep::new("btn.dbl", "reset")], None)[0].ok);
            assert_eq!(reset_hits.load(Ordering::Relaxed), 1);
        },
    );
}

#[test]
fn menu_and_context_menu_positioning_and_layer_dismiss() {
    let clamped = clamp_menu_position(
        MenuRect::new(750.0, 560.0, 80.0, 30.0),
        180.0,
        120.0,
        800.0,
        600.0,
        MenuPlacement::BottomStart,
        4.0,
        8.0,
    );
    assert!(clamped.flipped_y);
    assert_eq!(clamped.y, 436.0);
    assert_eq!(clamped.x, 612.0);

    let ctx_pos = clamp_context_menu_position(790.0, 590.0, 160.0, 100.0, 800.0, 600.0, 8.0);
    assert!(ctx_pos.x <= 800.0 - 160.0 - 8.0);
    assert!(ctx_pos.y <= 600.0 - 100.0 - 8.0);

    let picked = Arc::new(Mutex::new(Vec::<String>::new()));
    let picked_cb = Arc::clone(&picked);
    let slot: Rc<RefCell<Option<(ContextMenuParts, crate::AgentLayerStack)>>> =
        Rc::new(RefCell::new(None));
    let slot_w = Rc::clone(&slot);
    let mut harness = AgentCoreHarness::mount(move || {
        let open = signal(false);
        let ctx = use_context_menu_parts(
            ContextMenuPartsConfig::from_signal("ctx.file", "File Actions", open)
                .items(vec![
                    MenuItem::new("rename", "Rename"),
                    MenuItem::new("delete", "Delete").disabled(true),
                ])
                .on_select(move |k| {
                    picked_cb.lock().unwrap().push(k.to_string());
                }),
        );
        let layers = use_layer_stack().unwrap();
        let node = ctx.bind_menu(
            view()
                .child(ctx.bind_item(view(), "rename", "Rename"))
                .child(ctx.bind_item(view(), "delete", "Delete")),
        );
        *slot_w.borrow_mut() = Some((ctx, layers));
        node
    });

    harness.with_agent(move |reg| {
        let (ctx, layers) = slot.borrow().clone().unwrap();
        ctx.open_at(100.0, 120.0).unwrap();
        assert!(ctx.is_open());
        assert_eq!(ctx.anchor_point(), Some((100.0, 120.0)));
        assert!(
            ctx.clamped_position(150.0, 80.0, 800.0, 600.0, 8.0)
                .is_some()
        );

        // Disabled item fails cleanly.
        assert!(ctx.select("delete").is_err());

        // Valid item invokes callback and auto-closes.
        ctx.select("rename").unwrap();
        assert_eq!(*picked.lock().unwrap(), vec!["rename".to_string()]);
        assert!(!ctx.is_open());

        // Agent open + Escape dismiss via layer stack.
        assert!(reg.act(&[AgentStep::new("ctx.file", "open")], None)[0].ok);
        assert!(ctx.is_open());
        layers.dismiss_top(LayerDismissReason::EscapeKey);
        assert!(!ctx.is_open());
    });
}

#[test]
fn sortable_list_drag_keyboard_and_agent_actions() {
    let slot: Slot<(SortableListParts, Signal<Vec<String>>)> = Rc::new(RefCell::new(None));
    let slot_w = Rc::clone(&slot);
    let mut harness = AgentCoreHarness::mount(move || {
        let order = signal(vec!["a".to_string(), "b".to_string(), "c".to_string()]);
        let list = use_sortable_list_parts(
            SortableListPartsConfig::from_signal("sort.layers", "Layers", order)
                .axis(ReorderAxis::Vertical)
                .item_extent(40.0),
        );
        let node = list.bind_list(
            view()
                .child(list.bind_item(view(), "a", "Layer A"))
                .child(list.bind_item(view(), "b", "Layer B"))
                .child(list.bind_item(view(), "c", "Layer C")),
        );
        *slot_w.borrow_mut() = Some((list, order));
        node
    });

    harness.with_agent(move |reg| {
        let (list, order) = slot.borrow().clone().unwrap();
        // Drag preview + cancel leaves committed order unchanged.
        list.start_drag("a");
        list.update_drag(0.0, 80.0);
        assert_eq!(list.display_order(), vec!["b", "c", "a"]);
        list.cancel_drag();
        assert_eq!(list.display_order(), vec!["a", "b", "c"]);

        // Drag + commit updates signal.
        list.start_drag("a");
        list.update_drag(0.0, 40.0);
        let commit = list.commit_drag(ReorderReason::Drag).unwrap().unwrap();
        assert_eq!(commit.order, vec!["b", "a", "c"]);
        assert_eq!(order.get(), vec!["b", "a", "c"]);

        // Keyboard Alt+ArrowDown moves item down.
        assert!(list.handle_item_key("b", "Alt+ArrowDown").unwrap());
        assert_eq!(order.get(), vec!["a", "b", "c"]);

        // Agent moveItem action.
        let mut step = AgentStep::new("sort.layers", "moveItem");
        step.args = vec![json!("c"), json!(0)];
        let res = reg.act(&[step], None);
        assert!(res[0].ok);
        assert_eq!(order.get(), vec!["c", "a", "b"]);
    });
}

#[test]
fn number_field_scrub_area_supports_precision_commit_and_cancel() {
    AgentTestHarness::with_setup(
        |_reg| {
            let val = signal(10.0_f64);
            let field = use_number_field_parts(
                RangePartsConfig::from_signal("num.radius", "Radius", val)
                    .bounds(0.0, 100.0, 0.5)
                    .scrub_sensitivity(1.0),
            );
            (field, val)
        },
        |_reg, (field, val)| {
            assert!(field.handle().is_some());
            assert!(!field.is_scrubbing());

            // Begin scrub, move +10 normal -> 20.0, then +10 precise (0.1x) -> 21.0.
            field.begin_scrub(100.0);
            assert!(field.is_scrubbing());
            assert_eq!(field.update_scrub(110.0, false), Some(20.0));
            assert_eq!(field.update_scrub(120.0, true), Some(21.0));
            assert_eq!(field.scrub_draft(), Some(21.0));
            // Underlying signal hasn't committed yet.
            assert_eq!(val.get(), 10.0);

            let commit = field.commit_scrub().unwrap().unwrap();
            assert!(commit.changed);
            assert_eq!(commit.value, 21.0);
            assert_eq!(val.get(), 21.0);
            assert!(!field.is_scrubbing());

            // Cancel reverts draft and leaves committed value untouched.
            field.begin_scrub(0.0);
            assert_eq!(field.update_scrub(50.0, false), Some(71.0));
            assert_eq!(field.cancel_scrub(), Some(21.0));
            assert_eq!(val.get(), 21.0);
        },
    );
}

#[test]
fn split_pane_parts_drag_keyboard_reset_and_agent_actions() {
    use nsh_ui_behaviors::{SplitterConfig, SplitterOrientation};

    AgentTestHarness::with_setup(
        |_reg| {
            let size = signal(240.0_f64);
            let split = use_split_pane_parts(SplitPanePartsConfig::from_signal(
                "split.sidebar",
                "Sidebar Split",
                size,
                SplitterConfig::new()
                    .orientation(SplitterOrientation::Horizontal)
                    .bounds(150.0, 400.0)
                    .default_size(240.0)
                    .keyboard_step(20.0)
                    .large_step(60.0),
            ));
            (split, size)
        },
        |reg, (split, size)| {
            assert!(split.handle().is_some());
            assert_eq!(split.size(), 240.0);

            // Drag + cancel restores origin.
            split.begin_drag(240.0);
            assert_eq!(split.update_drag(340.0), 340.0);
            assert_eq!(split.cancel_drag(), 240.0);
            assert_eq!(size.get(), 240.0);

            // Keyboard ArrowRight + Shift large step.
            assert!(split.handle_key("ArrowRight", true).unwrap());
            assert_eq!(size.get(), 300.0);

            // Agent reset action restores default_size.
            assert!(reg.act(&[AgentStep::new("split.sidebar", "reset")], None)[0].ok);
            assert_eq!(size.get(), 240.0);

            // Agent setSize clamps to max_size.
            let mut step = AgentStep::new("split.sidebar", "setSize");
            step.args = vec![json!(999.0)];
            assert!(reg.act(&[step], None)[0].ok);
            assert_eq!(size.get(), 400.0);
        },
    );
}

#[test]
fn shortcut_registry_scopes_modal_pause_and_palette_projection() {
    use nsh_ui_behaviors::{
        ShortcutBinding, ShortcutChord, ShortcutContext, ShortcutModifiers, ShortcutScope,
        ShortcutWhen,
    };

    AgentTestHarness::with_setup(
        |_reg| {
            let shortcuts = provide_shortcut_registry();
            let modal_open = signal(false);
            let hits = Arc::new(AtomicUsize::new(0));
            let hits_cb = Arc::clone(&hits);

            shortcuts.register(
                ShortcutBinding::new("cmd.palette", "Open Palette", ShortcutChord::cmd("k"))
                    .when(ShortcutWhen::Always)
                    .group("Navigation"),
                move || {
                    hits_cb.fetch_add(1, Ordering::Relaxed);
                },
            );
            use_shortcut_scope(ShortcutScope::new("editor"));
            use_modal_shortcut_pause("confirm.alert", modal_open);
            (shortcuts, modal_open, hits)
        },
        |_reg, (shortcuts, modal_open, hits)| {
            assert!(shortcuts.is_scope_active(Some("editor")));
            assert_eq!(
                shortcuts.dispatch("k", ShortcutModifiers::CMD, ShortcutContext::EDITING),
                Some("cmd.palette".to_string())
            );
            assert_eq!(hits.load(Ordering::Relaxed), 1);

            // Modal pause blocks global shortcuts while open.
            modal_open.set(true);
            assert!(!shortcuts.is_scope_active(None));
            assert_eq!(
                shortcuts.dispatch("k", ShortcutModifiers::CMD, ShortcutContext::NORMAL),
                None
            );
            assert_eq!(hits.load(Ordering::Relaxed), 1);

            // Closing modal restores global shortcuts and projects palette items.
            modal_open.set(false);
            let palette_items = shortcuts.command_palette_items();
            assert_eq!(palette_items.len(), 1);
            assert_eq!(palette_items[0].group.as_deref(), Some("Navigation"));
            assert!(!palette_items[0].disabled);
        },
    );
}

#[test]
fn autocomplete_parts_detects_trigger_filters_and_accepts() {
    use nsh_ui_behaviors::{AutocompleteItem, TriggerConfig};

    AgentTestHarness::with_setup(
        |_reg| {
            let accepted = Arc::new(Mutex::new(Vec::<String>::new()));
            let acc_cb = Arc::clone(&accepted);
            let ac = use_autocomplete_parts(
                AutocompletePartsConfig::new("ac.slash", "Slash Commands", TriggerConfig::new('/'))
                    .items(vec![
                        AutocompleteItem::new("plan".to_string(), "/plan")
                            .description("Create a plan"),
                        AutocompleteItem::new("compact".to_string(), "/compact")
                            .description("Compact context"),
                    ])
                    .on_accept(move |a| {
                        acc_cb.lock().unwrap().push(a.replacement.clone());
                    }),
            );
            (ac, accepted)
        },
        |_reg, (ac, accepted)| {
            assert!(ac.handle().is_some());
            assert!(!ac.is_open());

            let text = "hello /pl";
            let span = ac.update_text(text, text.len()).expect("trigger span");
            assert_eq!(span.query, "pl");
            assert!(ac.is_open());
            assert_eq!(ac.highlighted().as_deref(), Some("plan"));

            let acc = ac.handle_key("Enter").unwrap().unwrap();
            let (updated, cursor) = acc.apply(text);
            assert_eq!(updated, "hello /plan ");
            assert_eq!(cursor, updated.len());
            assert_eq!(*accepted.lock().unwrap(), vec!["/plan ".to_string()]);
            assert!(!ac.is_open());
        },
    );
}

#[test]
fn toast_and_banner_parts_dedupe_expire_and_dismiss() {
    use nsh_ui_behaviors::{ToastItem, ToastSeverity};

    AgentTestHarness::with_setup(
        |_reg| {
            let action_hits = Arc::new(AtomicUsize::new(0));
            let act_cb = Arc::clone(&action_hits);
            let toasts = use_toast_parts(
                ToastPartsConfig::new("app.toasts", "Notifications")
                    .max_visible(2)
                    .on_action(move |_id, _label| {
                        act_cb.fetch_add(1, Ordering::Relaxed);
                    }),
            );
            let banner = use_banner_parts(BannerPartsConfig::new("app.banner", "Status Banner"));
            (toasts, banner, action_hits)
        },
        |reg, (toasts, banner, action_hits)| {
            assert!(toasts.handle().is_some());
            assert!(banner.handle().is_some());

            toasts.push(
                ToastItem::new("Saved")
                    .severity(ToastSeverity::Success)
                    .action_label("Undo"),
                1_000,
            );
            toasts.push(
                ToastItem::new("Network Error")
                    .severity(ToastSeverity::Error)
                    .dedupe_key("net"),
                1_100,
            );
            assert_eq!(toasts.len(), 2);

            let first_id = toasts.items()[0].id;
            assert!(toasts.trigger_action(first_id));
            assert_eq!(action_hits.load(Ordering::Relaxed), 1);

            // Tick past Success 3_000ms duration: Success expires, sticky Error remains.
            let expired: Vec<u64> = toasts.tick(5_000).into_iter().map(|t| t.id).collect();
            assert_eq!(expired, vec![first_id]);
            assert_eq!(toasts.len(), 1);

            // Agent dismissAll clears remaining toasts.
            assert!(reg.act(&[AgentStep::new("app.toasts", "dismissAll")], None)[0].ok);
            assert!(toasts.is_empty());

            // Banner single-slot behavior.
            banner.show(
                ToastItem::new("Offline").severity(ToastSeverity::Warning),
                100,
            );
            assert!(banner.is_visible());
            assert_eq!(banner.current().unwrap().title, "Offline");
            banner.dismiss();
            assert!(!banner.is_visible());
        },
    );
}

#[test]
fn table_and_tree_dynamic_providers_and_callbacks_work() {
    AgentTestHarness::with_setup(
        |_reg| {
            let dynamic_rows = signal(vec![TableRowMeta::new("r1", "Row 1")]);
            let sorts = Arc::new(Mutex::new(
                Vec::<(Option<String>, Option<SortDirection>)>::new(),
            ));
            let selects = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
            let sorts_cb = Arc::clone(&sorts);
            let selects_cb = Arc::clone(&selects);

            let table = use_table_parts(
                TablePartsConfig::new("tbl.dyn", "Workspaces", vec![])
                    .rows_fn(move || dynamic_rows.get())
                    .on_sort(move |col, dir| {
                        sorts_cb
                            .lock()
                            .unwrap()
                            .push((col.map(str::to_string), dir));
                    })
                    .on_select(move |rows| {
                        selects_cb.lock().unwrap().push(rows.to_vec());
                    }),
            );

            let dynamic_nodes = signal(vec![TreeNode::new("root", "Root")]);
            let exp = signal(Vec::<String>::new());
            let sel = signal(None::<String>);
            let tree = use_tree_parts(
                TreePartsConfig::from_signals("tree.dyn", "Files", vec![], exp, sel)
                    .nodes_fn(move || dynamic_nodes.get()),
            );

            (table, tree, dynamic_rows, dynamic_nodes, sorts, selects)
        },
        |_reg, (table, tree, dynamic_rows, dynamic_nodes, sorts, selects)| {
            assert!(table.handle().is_some());
            assert!(tree.handle().is_some());

            dynamic_rows.set(vec![
                TableRowMeta::new("r1", "Row 1"),
                TableRowMeta::new("r2", "Row 2"),
            ]);
            table.toggle_sort("name").unwrap();
            table.select_row("r2").unwrap();
            assert_eq!(
                *sorts.lock().unwrap(),
                vec![(Some("name".to_string()), Some(SortDirection::Asc))]
            );
            assert_eq!(*selects.lock().unwrap(), vec![vec!["r2".to_string()]]);

            dynamic_nodes.set(vec![
                TreeNode::new("root", "Root").has_children(true),
                TreeNode::new("child", "Child").parent("root"),
            ]);
            tree.expand("root").unwrap();
            assert!(tree.is_node_visible("child"));
        },
    );
}

#[test]
fn closure_dialog_reconciles_synchronously_in_layer_stack_without_effect_flush() {
    AgentTestHarness::run(|_reg| {
        let open_prompt = signal(None::<String>);
        let _dialog = use_dialog_parts(DialogPartsConfig::new(
            "dlg.sync",
            "Sync Prompt",
            move || open_prompt.try_get().is_some_and(|o| o.is_some()),
            move |next| {
                if !next {
                    let _ = open_prompt.try_set(None);
                }
            },
        ));
        let layers = use_layer_stack().expect("layer stack provided");

        // Mutate underlying Signal<Option<T>> directly without flushing effects.
        open_prompt.set(Some("prompt-1".to_string()));
        assert_eq!(layers.top_id_untracked().as_deref(), Some("dlg.sync"));

        let dismissed = layers.dismiss_top(LayerDismissReason::EscapeKey);
        assert_eq!(dismissed.map(|d| d.id).as_deref(), Some("dlg.sync"));
        assert!(open_prompt.get().is_none());
    });
}

#[test]
fn codex_review_fixes_menu_confirm_split_sync_sortable_reactive_and_palette_escape() {
    use nsh_core::prelude::effect;
    use nsh_ui_behaviors::{SplitterConfig, SplitterOrientation};

    // 1. CommandPalette respects `close_on_escape(false)`.
    AgentTestHarness::with_setup(
        |_reg| {
            let open = signal(true);
            use_command_palette_parts(
                CommandPalettePartsConfig::new("pal.noesc", "Palette", open, move |v| {
                    open.set(v);
                })
                .close_on_escape(false),
            )
        },
        |_reg, pal| {
            assert!(!pal.handle_input_key("Escape"));
            assert!(pal.is_open());
        },
    );

    // 2. SplitPane syncs external signal updates into behavior for drag/step/snapshot.
    AgentTestHarness::with_setup(
        |_reg| {
            let size = signal(200.0_f64);
            let split = use_split_pane_parts(SplitPanePartsConfig::from_signal(
                "split.ext",
                "Ext Split",
                size,
                SplitterConfig::new()
                    .orientation(SplitterOrientation::Horizontal)
                    .bounds(100.0, 500.0)
                    .keyboard_step(25.0),
            ));
            (split, size)
        },
        |reg, (split, size)| {
            size.set(350.0);
            assert_eq!(split.size(), 350.0);
            split.step_increase(false).unwrap();
            assert_eq!(size.get(), 375.0);
            let snap = reg.snapshot(&nsh_ui_agent::AgentSnapshotOptions::default());
            let comp = snap
                .iter()
                .find(|c| c.label.as_deref() == Some("Ext Split"))
                .unwrap();
            assert_eq!(comp.state["size"], json!(375.0));
        },
    );

    // 3. Menu item `confirm` blocks unconfirmed `menu.select` and registers confirmed `menu-item`.
    let slot: Slot<MenuParts> = Rc::new(RefCell::new(None));
    let slot_w = Rc::clone(&slot);
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_cb = Arc::clone(&hits);
    let mut harness = AgentCoreHarness::mount(move || {
        let open = signal(true);
        let menu = use_menu_parts(
            MenuPartsConfig::from_signal("menu.guarded", "Danger Menu", open).items(vec![
                MenuItem::new("delete", "Delete")
                    .confirm("Delete permanently?")
                    .on_select(move || {
                        hits_cb.fetch_add(1, Ordering::Relaxed);
                    }),
            ]),
        );
        let node = menu.bind_menu(view().child(menu.bind_item(view(), "delete", "Delete")));
        *slot_w.borrow_mut() = Some(menu);
        node
    });
    harness.with_agent(move |reg| {
        let _menu = slot.borrow().clone().unwrap();
        let mut step = AgentStep::new("menu.guarded", "select");
        step.args = vec![json!("delete")];
        let res = reg.act(&[step], None);
        assert!(!res[0].ok, "menu.select must not bypass item confirm");
        assert_eq!(hits.load(Ordering::Relaxed), 0);

        // Confirmed invocation through `menu.guarded.item.delete` succeeds via two-phase guardrail.
        crate::testing::assert_confirm_token_guardrail(
            reg,
            "menu.guarded.item.delete",
            "press",
            &[],
        );
        assert_eq!(hits.load(Ordering::Relaxed), 1);
    });

    // 4. SortableList `display_order()` reacts to drag preview updates and cancels.
    let observed = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
    let obs_cb = Arc::clone(&observed);
    let sort_slot: Slot<SortableListParts> = Rc::new(RefCell::new(None));
    let sort_slot_w = Rc::clone(&sort_slot);
    let mut sort_harness = AgentCoreHarness::mount(move || {
        let order = signal(vec!["a".to_string(), "b".to_string()]);
        let list = use_sortable_list_parts(
            SortableListPartsConfig::from_signal("sort.react", "Reactive", order).item_extent(40.0),
        );
        let list_eff = list.clone();
        effect(move || {
            obs_cb.lock().unwrap().push(list_eff.display_order());
        });
        let node = list.bind_list(view());
        *sort_slot_w.borrow_mut() = Some(list);
        node
    });
    let sort_slot_cancel = Rc::clone(&sort_slot);
    sort_harness.with_agent(move |_reg| {
        let list = sort_slot.borrow().clone().unwrap();
        list.start_drag("a");
        list.update_drag(0.0, 40.0);
    });
    assert_eq!(
        observed.lock().unwrap().last().unwrap(),
        &vec!["b".to_string(), "a".to_string()]
    );
    sort_harness.with_agent(move |_reg| {
        let list = sort_slot_cancel.borrow().clone().unwrap();
        list.cancel_drag();
    });
    assert_eq!(
        observed.lock().unwrap().last().unwrap(),
        &vec!["a".to_string(), "b".to_string()]
    );
}

#[test]
fn sortable_set_order_permutation_and_scrub_bounds_reactivity() {
    // 1. SortableList `setOrder` rejects non-permutations and accepts valid permutations.
    let order_slot: Slot<Signal<Vec<String>>> = Rc::new(RefCell::new(None));
    let order_slot_w = Rc::clone(&order_slot);
    let mut sort_harness = AgentCoreHarness::mount(move || {
        let order = signal(vec!["a".to_string(), "b".to_string(), "c".to_string()]);
        let list = use_sortable_list_parts(SortableListPartsConfig::from_signal(
            "sort.perm",
            "Permutation",
            order,
        ));
        *order_slot_w.borrow_mut() = Some(order);
        list.bind_list(view())
    });
    sort_harness.with_agent(move |reg| {
        let order = order_slot.borrow().unwrap();
        for bad in [
            json!(["a"]),
            json!(["a", "a", "b"]),
            json!(["a", "b", "unknown"]),
        ] {
            let mut step = AgentStep::new("sort.perm", "setOrder");
            step.args = vec![bad];
            let res = reg.act(&[step], None);
            assert!(!res[0].ok, "non-permutation setOrder must fail");
        }
        assert_eq!(
            order.get(),
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );

        let mut ok_step = AgentStep::new("sort.perm", "setOrder");
        ok_step.args = vec![json!(["c", "a", "b"])];
        let res = reg.act(&[ok_step], None);
        assert!(res[0].ok);
        assert_eq!(
            order.get(),
            vec!["c".to_string(), "a".to_string(), "b".to_string()]
        );
    });

    // 2. NumberField `scrub_sensitivity` before `bounds` uses final bounds and tracks scrub state reactively.
    let drafts = Arc::new(Mutex::new(Vec::<(bool, Option<f64>)>::new()));
    let drafts_cb = Arc::clone(&drafts);
    let nf_slot: Slot<NumberFieldParts> = Rc::new(RefCell::new(None));
    let nf_slot_w = Rc::clone(&nf_slot);
    let mut nf_harness = AgentCoreHarness::mount(move || {
        let val = signal(500.0_f64);
        let nf = use_number_field_parts(
            RangePartsConfig::from_signal("nf.scrub_order", "Width", val)
                .scrub_sensitivity(1.0)
                .bounds(0.0, 1000.0, 1.0),
        );
        let nf_eff = nf.clone();
        nsh_core::element::effect(move || {
            drafts_cb
                .lock()
                .unwrap()
                .push((nf_eff.is_scrubbing(), nf_eff.scrub_draft()));
        });
        let node = nf.bind_scrub_area(view());
        *nf_slot_w.borrow_mut() = Some(nf);
        node
    });
    let nf_slot_cancel = Rc::clone(&nf_slot);
    nf_harness.with_agent(move |_reg| {
        let nf = nf_slot.borrow().clone().unwrap();
        nf.begin_scrub(0.0);
        // Move past deadzone => 500 + 13 = 513 (not clamped to 100!).
        assert_eq!(nf.update_scrub(13.0, false), Some(513.0));
    });
    assert_eq!(*drafts.lock().unwrap().last().unwrap(), (true, Some(513.0)));
    nf_harness.with_agent(move |_reg| {
        let nf = nf_slot_cancel.borrow().clone().unwrap();
        assert_eq!(nf.cancel_scrub(), Some(500.0));
    });
    assert_eq!(*drafts.lock().unwrap().last().unwrap(), (false, None));

    // 3. SortableList rejects stale drag commit if backing list membership changed mid-drag.
    let stale_slot: Slot<(SortableListParts, Signal<Vec<String>>)> = Rc::new(RefCell::new(None));
    let stale_slot_w = Rc::clone(&stale_slot);
    let mut stale_harness = AgentCoreHarness::mount(move || {
        let order = signal(vec!["a".to_string(), "b".to_string()]);
        let list = use_sortable_list_parts(
            SortableListPartsConfig::from_signal("sort.stale", "Stale", order).item_extent(40.0),
        );
        let node = list.bind_list(view());
        *stale_slot_w.borrow_mut() = Some((list, order));
        node
    });
    stale_harness.with_agent(move |_reg| {
        let (list, order) = stale_slot.borrow().clone().unwrap();
        list.start_drag("a");
        list.update_drag(0.0, 40.0);
        // External mutation adds "c" before drop.
        order.set(vec!["a".to_string(), "b".to_string(), "c".to_string()]);
        assert_eq!(
            list.display_order(),
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
        assert!(
            list.commit_drag(ReorderReason::Imperative)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            order.get(),
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
    });

    // 4. Disabled parent Menu propagates disabled state to confirmed child menu-item controls.
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_cb = Arc::clone(&hits);
    let menu_dis_slot: Slot<Signal<bool>> = Rc::new(RefCell::new(None));
    let menu_dis_slot_w = Rc::clone(&menu_dis_slot);
    let mut menu_harness = AgentCoreHarness::mount(move || {
        let open = signal(true);
        let disabled = signal(true);
        let h = Arc::clone(&hits_cb);
        let menu = use_menu_parts(
            MenuPartsConfig::from_signal("menu.dis_parent", "Actions", open)
                .disabled_fn(move || disabled.get())
                .items(vec![
                    MenuItem::new("delete", "Delete")
                        .confirm("Delete?")
                        .on_select(move || {
                            h.fetch_add(1, Ordering::Relaxed);
                            Ok(())
                        }),
                ]),
        );
        *menu_dis_slot_w.borrow_mut() = Some(disabled);
        menu.bind_menu(view().child(menu.bind_item(view(), "delete", "Delete")))
    });
    menu_harness.with_agent(move |reg| {
        let _dis = menu_dis_slot.borrow().unwrap();
        let snap = reg.snapshot(&nsh_ui_agent::AgentSnapshotOptions::default());
        let item_node = snap
            .iter()
            .find(|c| c.component == "menu-item" && c.label.as_deref() == Some("Delete"))
            .expect("menu-item registered");
        assert_eq!(
            item_node.state.get("disabled"),
            Some(&json!(true)),
            "child menu-item must inherit parent disabled"
        );

        let step = AgentStep::new("menu.dis_parent.item.delete", "press");
        let res = reg.act(&[step], None);
        assert!(
            !res[0].ok,
            "disabled parent menu must block child menu-item"
        );
        assert_eq!(hits.load(Ordering::Relaxed), 0);
    });
}
