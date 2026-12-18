//! The micro USB device port: log console and firmware update in one USB
//! device, plus the housekeeping that makes updates safe.
//!
//! - **Console**: a USB serial port (`cat /dev/ttyACM0`). There is no debug
//!   probe in this project, so this is where `log::info!` ends up.
//! - **Update**: a standard USB DFU interface. `dfu-util` sends a new image
//!   while the firmware keeps running; it is written to the DFU partition,
//!   marked as pending, and the board resets. The bootloader swaps it in.
//! - **Confirmation**: a new image is on probation. Once it has been up for
//!   [`CONFIRM_AFTER`] with this task still serving USB (which means it can
//!   receive the *next* update) it is marked good. If it resets before that,
//!   for any reason, the bootloader swaps the previous image back.
//! - **Watchdog**: fed from here. A firmware that hangs or panics is reset
//!   after [`WATCHDOG`], which turns "hangs" into "resets" for the rule above.

use core::cell::RefCell;

use embassy_boot_stm32::{AlignedBuffer, BlockingFirmwareState, BlockingFirmwareUpdater, FirmwareUpdaterConfig, State};
use embassy_embedded_hal::flash::partition::BlockingPartition;
use embassy_futures::join::join3;
use embassy_stm32::flash::{Flash, WRITE_SIZE};
use embassy_stm32::peripherals::{FLASH, IWDG, USB_OTG_FS};
use embassy_stm32::usb::Driver;
use embassy_stm32::wdg::IndependentWatchdog;
use embassy_stm32::Peri;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::blocking_mutex::Mutex;
use embassy_time::{Duration, Instant, Ticker};
use embassy_usb::class::cdc_acm::device::{CdcAcmClass, Config as CdcAcmConfig, State as CdcAcmState};
use embassy_usb::Builder;
use embassy_usb_dfu::consts::DfuAttributes;
use embassy_usb_dfu::{new_state, usb_dfu, Reset};

/// The device side USB driver.
pub type UsbDriver = Driver<'static, USB_OTG_FS>;

/// USB identity. This is the Axoloti Core's own ID: the board *is* one, and
/// the udev rule every Axoloti user already has grants access to it, so
/// `dfu-util` works without root. Development choice, to be replaced by an
/// ID of our own before anything is distributed.
pub const USB_ID: (u16, u16) = (0x16C0, 0x0442);

/// Uptime after which a new firmware counts as good.
pub const CONFIRM_AFTER: Duration = Duration::from_secs(5);

/// Watchdog timeout. Must exceed the longest stall, which is erasing one
/// 128 K flash sector while receiving an update (up to about 2 s).
pub const WATCHDOG: Duration = Duration::from_secs(8);

// Flash layout; keep in sync with memory.x and ../axoloti-boot/src/main.rs.
const ACTIVE_SIZE: u32 = 384 * 1024;
const DFU_SIZE: u32 = 512 * 1024;
const STATE_SIZE: u32 = 64 * 1024;

/// Size of one DFU download block.
const BLOCK: usize = 4096;

struct SystemReset;

impl Reset for SystemReset {
    fn reset(&self) {
        cortex_m::peripheral::SCB::sys_reset()
    }
}

/// Runs the device port forever. Spawn it first: it starts the watchdog and
/// keeps messages logged before the laptop opens the console.
pub async fn run(driver: UsbDriver, flash: Peri<'static, FLASH>, watchdog: Peri<'static, IWDG>) -> ! {
    let mut watchdog = IndependentWatchdog::new(watchdog, WATCHDOG.as_micros() as u32);
    watchdog.unleash();

    // Partitions as in the bootloader: state is all of flash region 2 (one
    // 64 K sector), the DFU partition follows ACTIVE in region 3.
    let regions = Flash::new_blocking(flash, Default::default()).into_blocking_regions();
    let state_flash = Mutex::<NoopRawMutex, _>::new(RefCell::new(regions.bank1_region2));
    let firmware_flash = Mutex::<NoopRawMutex, _>::new(RefCell::new(regions.bank1_region3));
    let partitions = || FirmwareUpdaterConfig {
        dfu: BlockingPartition::new(&firmware_flash, ACTIVE_SIZE, DFU_SIZE),
        state: BlockingPartition::new(&state_flash, 0, STATE_SIZE),
    };

    let mut magic = AlignedBuffer([0; WRITE_SIZE]);
    let updater = BlockingFirmwareUpdater::new(partitions(), &mut magic.0);
    let mut dfu_state = new_state(updater, DfuAttributes::CAN_DOWNLOAD, SystemReset);

    let mut confirm_magic = AlignedBuffer([0; WRITE_SIZE]);
    let mut boot_state = BlockingFirmwareState::from_config(partitions(), &mut confirm_magic.0);

    let mut config = embassy_usb::Config::new(USB_ID.0, USB_ID.1);
    config.manufacturer = Some("neopush");
    config.product = Some("neopush (Axoloti Core)");
    config.max_power = 100;

    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 64];
    let mut control_buf = [0; BLOCK];
    let mut cdc_state = CdcAcmState::new();
    let mut builder = Builder::new(
        driver,
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let console = CdcAcmClass::new(&mut builder, &mut cdc_state, CdcAcmConfig::new());
    usb_dfu::<_, _, _, _, BLOCK>(&mut builder, &mut dfu_state, |_| {});
    let mut device = builder.build();

    let logger = embassy_usb_logger::with_class!(4096, log::LevelFilter::Info, console);

    let housekeeping = async {
        let mut confirmed = false;
        let mut ticker = Ticker::every(Duration::from_secs(1));
        loop {
            ticker.next().await;
            watchdog.pet();
            if !confirmed && Instant::now().as_micros() >= CONFIRM_AFTER.as_micros() {
                confirmed = true;
                match boot_state.get_state() {
                    Ok(State::Boot) => log::info!("update: running confirmed firmware"),
                    Ok(_) => match boot_state.mark_booted() {
                        Ok(()) => log::info!("update: new firmware confirmed as good"),
                        Err(e) => log::error!("update: could not confirm firmware: {:?}", e),
                    },
                    Err(e) => log::error!("update: could not read boot state: {:?}", e),
                }
            }
        }
    };

    join3(device.run(), logger, housekeeping).await;
    unreachable!()
}
