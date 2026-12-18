//! DIN MIDI on USART6 (31250 baud), pumped between the UART and two pipes.

use embassy_futures::join::join;
use embedded_io_async::Write;
use embassy_stm32::usart::{BufferedUart, Config, OutputConfig};
use embassy_stm32::gpio::Pull;

use crate::bridge::MidiPipe;

pub const BAUD: u32 = 31_250;

/// UART settings matching the board: open drain TX driving the DIN current
/// loop, RX with pull-up behind the opto coupler.
pub fn config() -> Config {
    let mut c = Config::default();
    c.baudrate = BAUD;
    c.tx_config = OutputConfig::OpenDrain;
    c.rx_pull = Pull::Up;
    c
}

/// Runs forever: `tx` pipe -> DIN out, DIN in -> `rx` pipe.
pub async fn run<const T: usize, const R: usize>(
    uart: BufferedUart<'static>,
    tx: &'static MidiPipe<T>,
    rx: &'static MidiPipe<R>,
) -> ! {
    let (mut utx, mut urx) = uart.split();
    let out = async {
        let mut buf = [0u8; 32];
        loop {
            let n = tx.read(&mut buf).await;
            if utx.write_all(&buf[..n]).await.is_err() {
                log::warn!("DIN tx error");
            }
        }
    };
    let inp = async {
        let mut buf = [0u8; 32];
        loop {
            match urx.read(&mut buf).await {
                // Dropping input when the core is not keeping up beats blocking the UART.
                Ok(n) => {
                    let _ = rx.try_write(&buf[..n]);
                }
                Err(e) => log::warn!("DIN rx error: {:?}", e),
            }
        }
    };
    join(out, inp).await;
    unreachable!()
}
