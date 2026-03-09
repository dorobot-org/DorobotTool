fn main() {
    let ports = serialport::available_ports().expect("No ports found!");
    for p in ports {
        println!("{}", p.port_name);
        match p.port_type {
            serialport::SerialPortType::UsbPort(info) => {
                println!("    Type: USB");
                println!("    VID:{:04x} PID:{:04x}", info.vid, info.pid);
                println!(
                    "    Serial Number: {}",
                    info.serial_number.as_ref().map_or("", String::as_str)
                );
                println!(
                    "    Manufacturer: {}",
                    info.manufacturer.as_ref().map_or("", String::as_str)
                );
                println!(
                    "    Product: {}",
                    info.product.as_ref().map_or("", String::as_str)
                );
            }
            serialport::SerialPortType::BluetoothPort => {
                println!("    Type: Bluetooth");
            }
            serialport::SerialPortType::PciPort => {
                println!("    Type: PCI");
            }
            serialport::SerialPortType::Unknown => {
                println!("    Type: Unknown");
            }
        }
    }
}
