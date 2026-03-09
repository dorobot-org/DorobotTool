//! USB 设备监控模块
//!
//! 使用 usb-resolver 库实现跨平台 USB 设备监控

mod monitor;

pub use monitor::UsbMonitorHandle;
