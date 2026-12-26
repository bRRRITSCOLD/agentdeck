//! A Workspace's Canvas (spec §15): its third side, its agents as cards on a plane that pans
//! and zooms, joined by its channels.

mod agent_panel;
mod camera;
mod card;
mod channel_panel;
mod edge;
mod grid;
mod hub;
mod live;
mod menu;
mod message_box;
mod minimap;
mod new_channel;
mod panel;
mod places;
mod posts;
mod selection;
mod tidy;
mod view;
mod workers;

pub use camera::Camera;
pub use card::{agent as card_agent, name as agent_label};
pub use grid::dots;
pub use panel::ChannelChip;
pub use places::Node;
pub use view::{CanvasRequest, CanvasView, CardAction, ChannelAction, mark_label, toast_failure};
