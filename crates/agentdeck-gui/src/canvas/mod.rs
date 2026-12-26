//! A Workspace's Canvas (spec §15): its third side, its agents as cards on a plane that pans
//! and zooms.

mod camera;
mod card;
mod menu;
mod places;
mod view;

pub use camera::Camera;
pub use card::{agent as card_agent, name as agent_label};
pub use view::{CanvasView, CardAction, CardRequest};
