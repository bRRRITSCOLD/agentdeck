//! A Workspace's Canvas (spec §15): its third side, its agents as cards on a plane that pans
//! and zooms, joined by its channels.

mod camera;
mod card;
mod edge;
mod hub;
mod menu;
mod new_channel;
mod places;
mod view;

pub use camera::Camera;
pub use card::{agent as card_agent, name as agent_label};
pub use places::Node;
pub use view::{CanvasRequest, CanvasView, CardAction, ChannelAction};
