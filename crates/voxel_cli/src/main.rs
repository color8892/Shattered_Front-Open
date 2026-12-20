mod bridge;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os().nth(1).is_some_and(|k| k == "--bridge") {
        return bridge::run();
    }
    println!("simulation: {} Hz", voxel_shared::TICK_HZ);
    if let Some(path) = std::env::args_os().nth(1) {
        let sizes = voxel_sim::model_sizes(&std::fs::read(path)?)?;
        println!(
            "models: {} dimensions: {:?} size signature: {:016x}",
            sizes.len(),
            sizes,
            voxel_sim::dimensions_hash(&sizes)
        );
    }
    Ok(())
}
