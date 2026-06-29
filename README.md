# sci-view-extractor

Extract PIC resources (game backgrounds) from Sierra SCI games as PNG images.

Supports SCI0 (EGA), SCI1 (VGA), and SCI1.1 (VGA) games. Each PIC produces three output images:

- **Visual** - the background artwork as a 24-bit RGB PNG
- **Priority** - the priority screen as an 8-bit indexed PNG (indices 0-15), suitable for use as an AGS walk-behind mask
- **Control** - the control screen as an 8-bit indexed PNG (indices 0-15), suitable for use as an AGS region/walkable area mask

This tool was created to aid in the creation of [Sierra Quest](https://pointandclick.studio/games/sierra-quest) a fan-mdae point and click Sierra adventure game.

## Building

```
cargo build --release
```

## Usage

Extract all PICs from a game:

```
sci-view-extractor /path/to/game/directory /path/to/output
```

List available PIC resources without extracting:

```
sci-view-extractor /path/to/game/directory --list
```

Extract specific PICs by resource number:

```
sci-view-extractor /path/to/game/directory /path/to/output -r 100,200,300
```

### Options

| Option | Description |
|--------|-------------|
| `--list` | List PIC resources without extracting |
| `-r`, `--resources` | Extract only specific PIC numbers (comma-separated) |
| `-v`, `--verbose` | Verbose output |
| `--no-pad` | Disable padding 190px images to 200px |
| `--no-remap-priority` | Keep original SCI priority values instead of remapping to sequential walk-behind numbers |

### Output files

Each PIC produces three files in the output directory:

```
pic_100_visual.png
pic_100_priority.png
pic_100_control.png
```

### Priority remapping for AGS

By default, priority values are remapped to sequential walk-behind numbers (1, 2, 3, ...) for easy use in AGS. SCI games use priority values 0-15 but typically only a subset of these values appear in any given PIC. Without remapping, importing a priority mask into AGS would create walk-behind areas with scattered numbers (e.g. 4, 7, 12), requiring you to hunt through the menu to find them.

With remapping enabled (the default), the unique non-zero priority values are renumbered sequentially starting from 1. For example, if a PIC uses SCI priorities 0, 4, 7, and 12, they become 0, 1, 2, 3 in the output -- mapping directly to AGS walk-behind areas 1, 2, and 3.

Use `--no-remap-priority` to preserve the original SCI priority values if needed.

## Supported games

Tested against a range of Sierra SCI games:

| Format | Games |
|--------|-------|
| SCI0 (EGA) | Leisure Suit Larry 1 VGA |
| SCI1 (VGA) | Space Quest 1 VGA, King's Quest 5, Space Quest 4, Police Quest 3, Conquests of the Longbow, Police Quest 1 VGA, Leisure Suit Larry 5, Mixed-Up Mother Goose VGA |
| SCI1.1 (VGA) | King's Quest 6 CD, Leisure Suit Larry 6, EcoQuest 1 & 2, Quest for Glory 1 VGA, Quest for Glory 3, Space Quest 5, Freddy Pharkas, Laura Bow 2 |

SCI2/SCI32 games (e.g. Gabriel Knight 1, Quest for Glory 4) are not supported.

## How it works

The extractor reads Sierra's resource map and volume files to locate and decompress PIC resources, then renders them through a vector drawing engine or bitmap decoder depending on the SCI version.

### Resource loading

Sierra SCI games store resources in a `resource.map` index file paired with one or more `resource.nnn` volume files. The map format varies by version:

- **SCI0**: 6-byte entries with type/number packed into 2 bytes, volume/offset packed into 4 bytes. Terminated by six `0xFF` bytes.
- **SCI1**: Type-grouped sections with 6-byte entries (number + volume/offset). Each section has a type header.
- **SCI1.1**: Type-grouped sections with 5-byte entries. Volume files use a base-36 naming scheme.

Resources may be compressed using LZW (LSB or MSB variants), Huffman coding, or DCL/PKWARE implode. The compression method numbering is version-dependent -- the same method number maps to different algorithms in SCI0 vs SCI1+.

### PIC rendering

**SCI0 and SCI1 (vector)**: PICs are streams of drawing opcodes that build up the image procedurally. The vector engine implements:

- Line drawing (Bresenham's algorithm) in three coordinate formats (absolute, medium-relative, short-relative)
- Flood fill (stack-based, with EGA dithering support)
- Pattern stamps (circles/rectangles with optional texture)
- Palette manipulation (EGA palette swaps, VGA embedded palettes)
- Independent enable/disable of visual, priority, and control drawing

SCI1 PICs additionally require a post-decompression reordering step that unscrambles interleaved palette, priority, control, and vector data back into a sequential opcode stream.

**SCI1.1 (bitmap + vector)**: PICs have a header followed by a bitmap CEL for the visual screen (RLE-compressed with separate control and literal data streams) and a vector data section for priority/control screens. The palette is embedded in the PIC header.

### Palette handling

- **SCI0**: Fixed 16-color EGA palette (hardcoded)
- **SCI1/SCI1.1**: Loads palette resource 999 (or 0, or the first available) from the game. Individual PICs may also embed palette data in their vector stream.
