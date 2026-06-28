use std::path::PathBuf;
use std::process;

use anyhow::{Context, Result};
use clap::Parser;

use sci_view_extractor::output;
use sci_view_extractor::palette;
use sci_view_extractor::pic;
use sci_view_extractor::resource::map::ResourceMap;
use sci_view_extractor::resource::volume;
use sci_view_extractor::resource::SciVersion;

#[derive(Parser, Debug)]
#[command(name = "sci-view-extractor")]
#[command(about = "Extract PIC resources (backgrounds) from Sierra SCI games as PNG images")]
struct Args {
    /// Path to the game directory containing resource.map and resource files.
    game_dir: PathBuf,

    /// Output directory for extracted PNG files.
    #[arg(default_value = "output")]
    output_dir: PathBuf,

    /// List PIC resources without extracting.
    #[arg(long)]
    list: bool,

    /// Extract only specific PIC resource numbers (comma-separated).
    #[arg(long, short = 'r', value_delimiter = ',')]
    resources: Vec<u16>,

    /// Verbose output.
    #[arg(long, short)]
    verbose: bool,
}

fn main() {
    let args = Args::parse();

    if let Err(e) = run(&args) {
        eprintln!("Error: {e:#}");
        process::exit(1);
    }
}

fn run(args: &Args) -> Result<()> {
    // Find resource.map
    let map_path = volume::find_resource_map(&args.game_dir)
        .context("Could not find resource.map in game directory")?;

    let game_dir = map_path.parent().unwrap_or(&args.game_dir);

    if args.verbose {
        eprintln!("Found resource map: {}", map_path.display());
    }

    // Parse resource map
    let resource_map =
        ResourceMap::parse(&map_path).context("Failed to parse resource map")?;

    eprintln!(
        "SCI version: {:?} ({} total resources)",
        resource_map.version,
        resource_map.entries.len()
    );

    // Get PIC entries
    let mut pic_entries = resource_map.pic_entries();
    pic_entries.sort_by_key(|e| e.number);

    // Deduplicate by number (some games have duplicate entries for different volumes)
    pic_entries.dedup_by_key(|e| e.number);

    if pic_entries.is_empty() {
        eprintln!("No PIC resources found.");
        return Ok(());
    }

    // Filter by requested resources
    let pic_entries: Vec<_> = if args.resources.is_empty() {
        pic_entries
    } else {
        pic_entries
            .into_iter()
            .filter(|e| args.resources.contains(&e.number))
            .collect()
    };

    if args.list {
        eprintln!("PIC resources:");
        for entry in &pic_entries {
            eprintln!(
                "  PIC {:>3}  (volume: {}, offset: {:#08x})",
                entry.number, entry.volume, entry.offset
            );
        }
        eprintln!("{} PIC resources found.", pic_entries.len());
        return Ok(());
    }

    // Load game palette (for VGA games)
    let game_palette = load_game_palette(game_dir, &resource_map);

    if args.verbose {
        if game_palette.is_some() {
            eprintln!("Loaded game palette");
        } else {
            eprintln!("No game palette found (will use per-PIC or EGA palette)");
        }
    }

    // Extract PICs
    let total = pic_entries.len();
    let mut success = 0;
    let mut failed = 0;

    for (i, entry) in pic_entries.iter().enumerate() {
        eprint!(
            "\r[{}/{}] Extracting PIC {}...",
            i + 1,
            total,
            entry.number
        );

        match extract_pic(game_dir, entry, &resource_map, &game_palette, args) {
            Ok(()) => {
                success += 1;
                if args.verbose {
                    eprintln!(" OK");
                }
            }
            Err(e) => {
                failed += 1;
                eprintln!(" FAILED: {e:#}");
            }
        }
    }

    eprintln!("\rExtracted {success}/{total} PICs ({failed} failed)");
    eprintln!("Output: {}", args.output_dir.display());

    Ok(())
}

fn extract_pic(
    game_dir: &std::path::Path,
    entry: &sci_view_extractor::resource::ResourceEntry,
    resource_map: &ResourceMap,
    game_palette: &Option<[u8; 768]>,
    args: &Args,
) -> Result<()> {
    // Read and decompress the PIC resource
    let data = volume::read_resource(game_dir, entry, resource_map.version)
        .with_context(|| format!("Failed to read PIC {}", entry.number))?;

    if args.verbose {
        eprintln!("  PIC {} decompressed: {} bytes", entry.number, data.len());
    }

    // Decode the PIC into three screens
    let screens = pic::decode_pic(&data, resource_map.version, game_palette.as_ref())
        .with_context(|| format!("Failed to decode PIC {}", entry.number))?;

    // Export as PNG files
    output::export_pic(&screens, &args.output_dir, entry.number)
        .with_context(|| format!("Failed to export PIC {}", entry.number))?;

    Ok(())
}

/// Try to load the default game palette (usually palette 999 or 0).
fn load_game_palette(
    game_dir: &std::path::Path,
    resource_map: &ResourceMap,
) -> Option<[u8; 768]> {
    if resource_map.version == SciVersion::Sci0 {
        // SCI0 uses EGA - no palette resource needed
        return None;
    }

    // Try palette 999 first (common default), then 0
    for palette_num in [999, 0] {
        if let Some(entry) = resource_map.palette_entry(palette_num) {
            if let Ok(data) = volume::read_resource(game_dir, entry, resource_map.version) {
                if let Ok(pal) = palette::parse_palette_resource(&data) {
                    return Some(pal);
                }
            }
        }
    }

    // Try any available palette
    let palette_entries = resource_map.palette_entries();
    if let Some(entry) = palette_entries.first() {
        if let Ok(data) = volume::read_resource(game_dir, entry, resource_map.version) {
            if let Ok(pal) = palette::parse_palette_resource(&data) {
                return Some(pal);
            }
        }
    }

    None
}
