//! Spinning icon component for loading indicators
//!
//! Provides an animated spinning icon for use in loading states.

use std::time::Duration;

use gpui_kit::component::{Icon, IconName};
use gpui_kit::{Animation, AnimationExt, IntoElement, Pixels, Styled, Transformation, percentage};

/// Create a spinning loader icon with animation
pub fn spinning_loader(size: Pixels, color: gpui_kit::Hsla) -> impl IntoElement {
  Icon::new(IconName::Loader).size(size).text_color(color).with_animation(
    "spin",
    Animation::new(Duration::from_secs(1)).repeat(),
    |icon, delta| icon.transform(Transformation::rotate(percentage(delta))),
  )
}
