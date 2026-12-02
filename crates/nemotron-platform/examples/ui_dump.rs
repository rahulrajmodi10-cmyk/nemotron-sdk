//! Dump the current UI hierarchy and print a few parsed elements.
//!
//! Run: `cargo run -p nemotron-platform --example ui_dump`

use nemotron_platform::{SensorType, UiSelector, platform_sensors, platform_ui};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let ui = platform_ui();

    match ui.dump_hierarchy().await {
        Ok(xml) => {
            println!("dumped {} bytes of hierarchy", xml.len());
            let elements =
                nemotron_platform::android::parse_ui_hierarchy(&xml, &UiSelector::default());
            println!("parsed {} elements", elements.len());
            for element in elements.iter().take(8) {
                println!(
                    "- id={:?} text={:?} class={:?} clickable={} bounds={:?}",
                    element.resource_id,
                    element.text,
                    element.class,
                    element.clickable,
                    element.bounds
                );
            }

            let clickable = nemotron_platform::android::parse_ui_hierarchy(
                &xml,
                &UiSelector {
                    clickable: Some(true),
                    ..Default::default()
                },
            );
            println!("{} clickable elements", clickable.len());
        }
        Err(e) => println!("ui dump unavailable: {e}"),
    }

    match ui.get_screen_size().await {
        Ok((w, h)) => println!("screen: {w}x{h}"),
        Err(e) => println!("screen size unavailable: {e}"),
    }

    let sensors = platform_sensors();
    println!("sensors: {:?}", sensors.list_sensors().await?);
    match sensors.read(SensorType::Accelerometer).await {
        Ok(reading) => println!("accelerometer: {:?}", reading.values),
        Err(e) => println!("accelerometer unavailable: {e}"),
    }

    Ok(())
}
