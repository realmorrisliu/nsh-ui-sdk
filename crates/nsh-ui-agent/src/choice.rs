use crate::types::AgentItem;

/// Zero-dependency contract mapping a Rust domain enum (e.g. tab keys, themes,
/// view modes) to canonical wire strings, display labels, and closed-option items
/// for the semantic Agent Bridge.
pub trait AgentChoice: Sized + Clone + PartialEq + 'static {
    /// Returns the canonical wire string (e.g. `"general"`, `"dark"`).
    fn to_wire(&self) -> &'static str;

    /// Parses a wire string into this variant, returning `None` for unknown values.
    fn from_wire(raw: &str) -> Option<Self>;

    /// Returns the full ordered list of closed options for `snapshot()` / `query()`.
    fn agent_items() -> Vec<AgentItem>;
}

/// Generates an [`AgentChoice`] implementation for an enum without any proc-macro
/// or external crate dependencies.
///
/// ```rust
/// use nsh_ui_agent::{AgentChoice, agent_choice};
///
/// #[derive(Clone, PartialEq, Debug)]
/// enum ThemeMode {
///     System,
///     Light,
///     Dark,
/// }
///
/// agent_choice! {
///     ThemeMode {
///         System => ("system", "System"),
///         Light => ("light", "Light"),
///         Dark => ("dark", "Dark"),
///     }
/// }
///
/// assert_eq!(ThemeMode::Dark.to_wire(), "dark");
/// assert_eq!(ThemeMode::from_wire("light"), Some(ThemeMode::Light));
/// assert_eq!(ThemeMode::agent_items().len(), 3);
/// ```
#[macro_export]
macro_rules! agent_choice {
    (
        $enum_ty:path {
            $( $variant:ident => ($wire:expr, $label:expr) ),* $(,)?
        }
    ) => {
        impl $crate::AgentChoice for $enum_ty {
            fn to_wire(&self) -> &'static str {
                match self {
                    $( Self::$variant => $wire, )*
                }
            }

            fn from_wire(raw: &str) -> Option<Self> {
                match raw {
                    $( $wire => Some(Self::$variant), )*
                    _ => None,
                }
            }

            fn agent_items() -> ::std::vec::Vec<$crate::AgentItem> {
                vec![
                    $( $crate::AgentItem::new($wire, $label), )*
                ]
            }
        }
    };
}
