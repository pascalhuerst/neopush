//! Log output as a USB serial port (CDC ACM) on the board's micro USB device
//! port. There is no debug probe in this project, so this is the console:
//! `cat /dev/ttyACM0` on the laptop that powers the board.

use embassy_stm32::peripherals::USB_OTG_FS;
use embassy_stm32::usb::Driver;

/// The device side USB driver used for logging.
pub type LogDriver = Driver<'static, USB_OTG_FS>;

/// Runs the logger forever. Spawn it first so early messages are kept
/// (they are buffered until the laptop opens the port).
pub async fn run(driver: LogDriver) -> ! {
    embassy_usb_logger::run!(4096, log::LevelFilter::Debug, driver);
}
