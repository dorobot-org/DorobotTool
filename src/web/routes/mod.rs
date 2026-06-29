//! 路由定义

mod health;
pub mod followers;
pub mod usb;

pub use followers::followers_routes;
pub use health::health_routes;
pub use usb::usb_routes;
