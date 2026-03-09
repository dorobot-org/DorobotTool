use usb_resolver::get_monitor;

fn main() {
    println!("Scanning USB devices...");
    let monitor = get_monitor();
    match monitor.scan_now() {
        Ok(devices) => {
            for dev in devices {
                println!(
                    "VID: {:04x}, PID: {:04x}, Serial: {:?}, PortPath: {}, SystemPath: {}",
                    dev.vid, dev.pid, dev.serial, dev.port_path, dev.system_path
                );
            }
        }
        Err(e) => println!("Error: {}", e),
    }
}
