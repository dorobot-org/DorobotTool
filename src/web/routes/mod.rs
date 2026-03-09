//! 路由定义

mod health;
pub mod usb;

pub use health::health_routes;
pub use usb::usb_routes;
