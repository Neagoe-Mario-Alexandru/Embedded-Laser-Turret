// +---------------------------------------------------------------------------+
// |                             PM/MA lab skel                                |
// +---------------------------------------------------------------------------+

//! By default, this app prints a "Hello world" message with `defmt`.

#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_net::StackResources;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::pwm::{Config as PwmConfig, Pwm, SetDutyCycle};
use embassy_rp::spi::{self, Spi};
use embassy_time::{Duration, Timer};
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
use fixed::traits::ToFixed;
use static_cell::StaticCell;
use {defmt_rtt as _, panic_probe as _};

use core::cell::RefCell;
use core::fmt::Write;
use display_interface_spi::SPIInterface;
use embassy_embedded_hal::shared_bus::blocking::spi::{SpiDevice};
use embassy_sync::blocking_mutex::{Mutex, raw::NoopRawMutex};
use embassy_time::Delay;
use mipidsi::models::ST7735s;
use mipidsi::options::{Orientation, Rotation};

use embedded_graphics::{
    mono_font::{MonoTextStyle, ascii::FONT_6X10},
    pixelcolor::Rgb565,
    prelude::*,
    text::Text,
};

// Use the logging macros provided by defmt.
use defmt::*;

// Import interrupts definition module
mod irqs;

const PWM_DIV: u64 = 64;
const PERIOD_US: usize = 20_000; // 20 ms period for 50 Hz
const MIN_PULSE_US: usize = 500; // 0.5 ms pulse for 0 degrees
const MAX_PULSE_US: usize = 1500; // 1.5 ms pulse for 90 degrees

// That's the limit of my servos
const MIN_ANGLE: i32 = 0;
const MAX_ANGLE: i32 = 90;

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    info!("Hello world!");

    // Peripherals
    let p = embassy_rp::init(Default::default());

    ///////////////////////////////////////////
    // Distance sensor
    // HC-SR04
    let mut trig = Output::new(p.PIN_13, Level::Low);
    let mut echo = Input::new(p.PIN_12, Pull::None);

    ///////////////////////////////////////////
    // Laser, buttons and buzzer

    let mut laser = Output::new(p.PIN_22, Level::Low);

    let fire = Input::new(p.PIN_19, Pull::Up);

    let reload = Input::new(p.PIN_18, Pull::Up);

    let x_right = Input::new(p.PIN_16, Pull::Up);

    let x_left = Input::new(p.PIN_17, Pull::Up);

    let y_top = Input::new(p.PIN_26, Pull::Up);

    let y_bot = Input::new(p.PIN_27, Pull::Up);

    // Number of shots left
    let mut shots_left = 3;

    // Config pwm buzzer
    let mut pwm_config = PwmConfig::default();
    pwm_config.divider = PWM_DIV.to_fixed();
    pwm_config.top = 1000;
    pwm_config.compare_a = 500;

    // Init buzzer
    let mut buzzer = Pwm::new_output_a(p.PWM_SLICE2, p.PIN_4, pwm_config);
    buzzer.set_duty_cycle(0);

    //////////////////////////////////////////
    ///
    // Servomotors control
    let mut servo_config: PwmConfig = Default::default();
    let mut servo_config_y: PwmConfig = Default::default();

    servo_config.top = 0xB71A;

    servo_config.divider = 64_i32.to_fixed();

    servo_config_y.top = 0xB71A;

    servo_config_y.divider = 64_i32.to_fixed();

    let min_pulse = (MIN_PULSE_US * servo_config.top as usize) / PERIOD_US;
    let max_pulse = (MAX_PULSE_US * servo_config.top as usize) / PERIOD_US;

    


    let mut servo = Pwm::new_output_a(p.PWM_SLICE1, p.PIN_2, servo_config.clone());
    // !!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!
    // FROM PIN_3 TO PIN_11
    let mut servo_y = Pwm::new_output_b(p.PWM_SLICE5, p.PIN_11, servo_config_y.clone());
    // !!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!




    // Initialize servo to center position (45 degrees)
    let mut current_angle = 45;
    let mut current_angle_y = 45;
    let center_pulse = set_servo_angle_pulse(current_angle, min_pulse, max_pulse);
    let center_pulse_y = set_servo_angle_pulse(current_angle_y, min_pulse, max_pulse);
    servo_config.compare_a = center_pulse;
    servo_config_y.compare_b = center_pulse_y;
    servo.set_config(&servo_config);
    servo_y.set_config(&servo_config_y);

    // For x-axis movement
    let mut x_left_pressed = false;
    let mut x_right_pressed = false;
    let mut last_servo_move = embassy_time::Instant::now();

    // For y-axis movement
    let mut y_top_pressed = false;
    let mut y_bot_pressed = false;
    let mut last_servo_move_y = embassy_time::Instant::now();


    /// ///////////////////////////////////////////////////////
    ///
    ///
    ///
    // Display
    let mut config = spi::Config::default();
    let mut screen_config = embassy_rp::spi::Config::default();
    screen_config.frequency = 32_000_000u32;
    screen_config.phase = embassy_rp::spi::Phase::CaptureOnSecondTransition;
    screen_config.polarity = embassy_rp::spi::Polarity::IdleHigh;

    // NO MISO, but it's required to initialize
    let miso = p.PIN_28;
    let mosi = p.PIN_15;
    let clk = p.PIN_14;
    let screen_rst = Output::new(p.PIN_20, Level::Low);
    let screen_dc = Output::new(p.PIN_21, Level::Low);
    let screen_cs = Output::new(p.PIN_9, Level::High);

    let spi = Spi::new_blocking(p.SPI1, clk, mosi, miso, screen_config);
    let spi_bus: Mutex<NoopRawMutex, _> = Mutex::new(RefCell::new(spi));
    let display_spi = SpiDevice::new(&spi_bus, screen_cs);

    let di = SPIInterface::new(display_spi, screen_dc);
    let mut screen = mipidsi::Builder::new(ST7735s, di)
        .reset_pin(screen_rst)
        .orientation(Orientation::new().rotate(Rotation::Deg180))
        .init(&mut Delay)
        .unwrap();

    ///////////////////////////////////////////////////////////////

    // Font and style of writing
    let style = MonoTextStyle::new(&FONT_6X10, Rgb565::WHITE);
    let line_height = FONT_6X10.character_size.height as i32 + 2; // Font height + 2px spacing

    // Clear screen
    screen.clear(Rgb565::BLACK).unwrap();

    // First line
    Text::new("Shoot 'em down!", Point::new(20, 20), style)
        .draw(&mut screen)
        .unwrap();

    // Second line
    Text::new("Target: ", Point::new(20, 20 + line_height), style)
        .draw(&mut screen)
        .unwrap();

    // Refresh only distance
    let distance_position = Point::new(20, 25 + line_height);
    let distance_clear_area = Rectangle::new(
        distance_position,
        Size::new(
            100,
            (line_height + line_height + line_height + line_height) as u32,
        ),
    );

    ////////////////////////////////////////////////////////////////////////////
    loop {
        // Color background and writing
        distance_clear_area
            .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
            .draw(&mut screen)
            .unwrap();
        let target_width = "Target: ".len() as i32 * FONT_6X10.character_size.width as i32;

        let mut buf = heapless::String::<10>::new();
        if let Some(distance) = measure_distance_cm(&mut trig, &mut echo).await {
            let mut buf = heapless::String::<10>::new();
            core::write!(
                &mut buf,
                "{}.{:02} cm",
                distance as u32,
                ((distance - (distance as u32 as f32)) * 100.0) as u32
            )
            .unwrap();

            Text::new(&buf, Point::new(20, 20 + line_height + line_height), style)
                .draw(&mut screen)
                .unwrap();
        } else {
            Text::new("--.-- cm", Point::new(20, 80), style)
                .draw(&mut screen)
                .unwrap();
        }

        buzzer.set_duty_cycle(0);

        // Reload system
        if reload.is_low() {
            shots_left = 3;
            Text::new(
                "Reloading...",
                Point::new(20, 20 + line_height + line_height + line_height),
                style,
            )
            .draw(&mut screen)
            .unwrap();
            Timer::after(Duration::from_secs(3)).await;
            info!("Shots reset to 3");
            Text::new(
                "Ready, cowboy!",
                Point::new(
                    20,
                    20 + line_height + line_height + line_height + line_height,
                ),
                style,
            )
            .draw(&mut screen)
            .unwrap();
            Timer::after(Duration::from_secs(2)).await;
        }

        // Firing system
        if fire.is_low() && shots_left > 0 {
            // Press the button - shot incoming - clear out the area
            shots_left -= 1;
            info!("Shots left: {}", shots_left);
            buzzer.set_duty_cycle(814);
            info!("Buzzer ON");
            Text::new(
                "ALARM!",
                Point::new(20, 20 + line_height + line_height + line_height),
                style,
            )
            .draw(&mut screen)
            .unwrap();
            Text::new(
                "CLEAR THE AREA!",
                Point::new(
                    20,
                    20 + line_height + line_height + line_height + line_height,
                ),
                style,
            )
            .draw(&mut screen)
            .unwrap();
            Text::new(
                "LASER INBOUND!",
                Point::new(
                    20,
                    20 + line_height + line_height + line_height + line_height + line_height,
                ),
                style,
            )
            .draw(&mut screen)
            .unwrap();

            Timer::after(Duration::from_secs(3)).await;
            buzzer.set_duty_cycle(0);
            info!("Buzzer OFF");

            laser.set_high();
            info!("Manual laser activation");
            Timer::after(Duration::from_secs(3)).await;
            laser.set_low();
        } else if shots_left == 0 && fire.is_low() {
            // No ammo left
            if shots_left == 0 {
                Text::new(
                    "No ammo, cowboy!",
                    Point::new(20, 20 + line_height + line_height + line_height),
                    style,
                )
                .draw(&mut screen)
                .unwrap();
            }
            buzzer.set_duty_cycle(814);
            Timer::after(Duration::from_millis(250)).await;
            buzzer.set_duty_cycle(0);
            Timer::after(Duration::from_millis(500)).await;
        }

        let now = embassy_time::Instant::now();
        // Move every 1 ms for smooth motion
        let servo_move_interval = Duration::from_millis(1);

        let now_y = embassy_time::Instant::now();
        // Move every 1 ms for smooth motion
        let servo_move_interval_y = Duration::from_millis(1);
        

        // X-axis movement
        if x_left.is_low() {
            if !x_left_pressed || now.duration_since(last_servo_move) >= servo_move_interval {
                x_left_pressed = true;
                if current_angle > MIN_ANGLE {
                    // Smaller steps for smoother movement
                    current_angle -= 10;
                    current_angle = current_angle.max(MIN_ANGLE);
                    let pulse = set_servo_angle_pulse(current_angle, min_pulse, max_pulse);
                    servo_config.compare_a = pulse;
                    servo.set_config(&servo_config);
                    last_servo_move = now;
                    info!("Servo moved left to {} degrees", current_angle);
                }
            }
        } else {
            x_left_pressed = false;
        }

        if x_right.is_low() {
            if !x_right_pressed || now.duration_since(last_servo_move) >= servo_move_interval {
                x_right_pressed = true;
                if current_angle < MAX_ANGLE {
                    // Smaller steps for smoother movement
                    current_angle += 10;
                    current_angle = current_angle.min(MAX_ANGLE);
                    let pulse = set_servo_angle_pulse(current_angle, min_pulse, max_pulse);
                    servo_config.compare_a = pulse;
                    servo.set_config(&servo_config);
                    last_servo_move = now;
                    info!("Servo moved right to {} degrees", current_angle);
                }
            }
        } else {
            x_right_pressed = false;
        }


        // Y-axis movement
        if y_top.is_low() {
            if !y_top_pressed || now_y.duration_since(last_servo_move_y) >= servo_move_interval_y {
                y_top_pressed = true;
                if current_angle_y < MAX_ANGLE {
                    // Smaller steps for smoother movement
                    current_angle_y += 10;
                    current_angle_y = current_angle_y.min(MAX_ANGLE);
                    let pulse_y = set_servo_angle_pulse(current_angle_y, min_pulse, max_pulse);
                    servo_config_y.compare_b = pulse_y;
                    servo_y.set_config(&servo_config_y);
                    last_servo_move_y = now_y;
                    info!("Servo Y moved up to {} degrees", current_angle_y);
                }
            }
        } else {
            y_top_pressed = false;
        }
        if y_bot.is_low() {
            if !y_bot_pressed || now_y.duration_since(last_servo_move_y) >= servo_move_interval_y {
                y_bot_pressed = true;
                if current_angle_y > MIN_ANGLE {
                    // Smaller steps for smoother movement
                    current_angle_y -= 10;
                    current_angle_y = current_angle_y.max(MIN_ANGLE);
                    let pulse_y = set_servo_angle_pulse(current_angle_y, min_pulse, max_pulse);
                    servo_config_y.compare_b = pulse_y;
                    servo_y.set_config(&servo_config_y);
                    last_servo_move_y = now_y;
                    info!("Servo Y moved down to {} degrees", current_angle_y);
                }
            }
        } else {
            y_bot_pressed = false;
        }

        Timer::after(Duration::from_millis(10)).await;
    }
}

pub async fn measure_distance_cm<'a>(trig: &mut Output<'a>, echo: &mut Input<'a>) -> Option<f32> {
    use embassy_time::{Duration, Instant, Timer};

    trig.set_low();
    Timer::after(Duration::from_micros(2)).await;

    trig.set_high();
    Timer::after(Duration::from_micros(10)).await;
    trig.set_low();

    let start = loop {
        if echo.is_high() {
            break Instant::now();
        }
    };

    let end = loop {
        if echo.is_low() {
            break Instant::now();
        }
    };

    let duration = end.duration_since(start).as_micros() as f32;

    // Distance in cm
    Some(duration / 58.0)
}

fn set_servo_angle_pulse(angle: i32, min_pulse: usize, max_pulse: usize) -> u16 {
    let angle = angle.clamp(MIN_ANGLE, MAX_ANGLE);
    let pulse_range = max_pulse - min_pulse;
    let angle_ratio = (angle - MIN_ANGLE) as f32 / (MAX_ANGLE - MIN_ANGLE) as f32;
    let pulse = min_pulse + (pulse_range as f32 * angle_ratio) as usize;
    pulse as u16
}

