//! The command line, which the Python package also provides.

use std::borrow::Cow;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Cursor, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use image::{DynamicImage, ImageFormat, RgbaImage};
use indicatif::{ProgressBar, ProgressStyle};
use serde::Serialize;

use crate::{
    Corners, DecodeOptions, DecodedImage, DecodedSymbol, Drawing, Logo, LogoPosition, Mask,
    ModuleShape, Palette, Payload, Picture, QoolrConfig, QoolrError, Redundancy, SIDES,
    UnreadableSymbol, capacity_bytes, decode_all, decode_burst, encode_bytes, encode_picture,
    open_image, parse_color, side_for_footprint,
};

const SUCCESS: u8 = 0;
/// Exit code for errors that have none of their own.
const FAILURE: u8 = 1;
/// Exit code if the images contain no symbol.
const NOTHING_FOUND: u8 = 3;
/// Exit code if symbols were found but not every message was recovered.
const NOT_RECOVERED: u8 = 4;
/// Camera pixels per module that also suit poor photos.
const SAFE_PIXELS_PER_MODULE: f32 = 2.4;
/// Bits per module of a palette taken from a picture.
const PICTURE_PALETTE_BITS: usize = 3;

/// Square color codes that hold kilobytes and survive photos, damage and cropping.
#[derive(Parser)]
#[command(name = "qoolr", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Turn a file or text into a symbol
    Encode(Box<EncodeArgs>),
    /// Read all symbols in photos
    ///
    /// Exit codes: 0 if every message was recovered, 1 for other errors, 2 for wrong usage,
    /// 3 if no symbol was found, 4 if a symbol was found but its message is damaged.
    #[command(verbatim_doc_comment)]
    Decode(DecodeArgs),
    /// List the icons for `encode --mask`
    Icons {
        /// Show only names that contain this text
        #[arg(default_value = "")]
        filter: String,
    },
    /// Show how many bytes fit into each size
    Capacity {
        /// Colors, as for `encode` except `picture`
        #[arg(long, default_value = "rgb8")]
        palette: Palette,
    },
}

#[derive(Args)]
struct EncodeArgs {
    #[command(flatten)]
    source: Source,
    /// PNG, WebP or SVG file, or `-` for PNG on standard output
    /// [default: draw in the terminal]
    #[arg(short, long)]
    output: Option<PathBuf>,
    #[command(flatten)]
    description: DescriptionArgs,
    #[command(flatten)]
    symbol: SymbolArgs,
    #[command(flatten)]
    style: StyleArgs,
}

#[derive(Args)]
#[group(required = true, multiple = false)]
struct Source {
    /// File with the message, or `-` for standard input
    input: Option<PathBuf>,
    /// Use this text as the message
    #[arg(short, long)]
    text: Option<String>,
}

#[derive(Args)]
struct DescriptionArgs {
    /// Name to store with the message [default: that of the input file]
    #[arg(long, value_name = "NAME")]
    file_name: Option<String>,
    /// Do not store the name of the input file
    #[arg(long, conflicts_with = "file_name")]
    no_file_name: bool,
    /// Kind of content to store with the message, such as `application/json`
    #[arg(long, value_name = "TYPE")]
    media_type: Option<String>,
}

impl DescriptionArgs {
    /// Adds the description to a message that comes from the file `input`, if any.
    fn describe<'a>(
        &'a self,
        mut payload: Payload<'a>,
        input: Option<&'a Path>,
    ) -> Result<Payload<'a>> {
        if let Some(media_type) = &self.media_type {
            payload = payload.with_media_type(media_type)?;
        }
        if let Some(name) = &self.file_name {
            return Ok(payload.with_file_name(name)?);
        }
        let Some(input) = input.filter(|path| !self.no_file_name && !is_dash(path)) else {
            return Ok(payload);
        };
        let name = input.file_name().and_then(|name| name.to_str());
        let named = name.and_then(|name| payload.clone().with_file_name(name).ok());
        Ok(named.unwrap_or_else(|| {
            tracing::warn!("the name of {} cannot be stored", input.display());
            payload
        }))
    }
}

#[derive(Args)]
#[command(next_help_heading = "Symbol")]
struct SymbolArgs {
    /// `rgb4`, `rgb8`, `rgb16`, a gradient and its number of colors (viridis8, magma4, ...), or
    /// colors such as `#14183c,#c8285a,#ff8c5a,#fff0dc`; `picture` takes 8 colors from `--picture`
    #[arg(long, default_value = "rgb8")]
    palette: PaletteChoice,
    /// Minimum share of error correction
    #[arg(long, value_enum, default_value = "high")]
    redundancy: Redundancy,
    /// Modules per side: 22, 28, 34, 40, or 58 to 580 in steps of 18 [default: the smallest that
    /// fits]
    #[arg(long, value_name = "MODULES")]
    side_modules: Option<usize>,
    /// Use the largest size that is readable when the symbol spans this many camera pixels
    #[arg(long, value_name = "PIXELS", conflicts_with = "side_modules")]
    footprint: Option<f32>,
    /// Cut the symbol into the shape of an icon (`heart`, `cat`, `github`, ... see `qoolr icons`)
    /// or of the silhouette in a picture file
    #[arg(long, value_name = "ICON OR IMAGE")]
    mask: Option<PathBuf>,
    /// Let the modules form this picture
    #[arg(long, value_name = "IMAGE")]
    picture: Option<PathBuf>,
    /// How far colors may move toward the picture, in percent; less is easier to read
    #[arg(
        long,
        value_name = "PERCENT",
        value_parser = share,
        default_value = "50",
        requires = "picture"
    )]
    picture_percent: Share,
    /// Store the message as it is
    #[arg(long)]
    no_compression: bool,
}

impl SymbolArgs {
    fn config(&self, picture: Option<&RgbaImage>) -> Result<QoolrConfig> {
        let palette = match (self.palette, picture) {
            (PaletteChoice::Fixed(palette), _) => palette,
            (PaletteChoice::Picture, Some(picture)) => {
                Palette::from_picture(picture, PICTURE_PALETTE_BITS)?
            }
            (PaletteChoice::Picture, None) => bail!("the palette `picture` needs --picture"),
        };
        let config = QoolrConfig::new()
            .with_palette(palette)
            .with_redundancy(self.redundancy)
            .with_compression(!self.no_compression);
        let side = match self.footprint {
            Some(pixels) => Some(
                side_for_footprint(pixels, SAFE_PIXELS_PER_MODULE)
                    .context("no symbol is readable at this footprint")?,
            ),
            None => self.side_modules,
        };
        let config = match side {
            Some(side) => config.with_side_modules(side),
            None => config,
        };
        Ok(match &self.mask {
            Some(mask) => config.with_mask(load_mask(mask)?),
            None => config,
        })
    }
}

/// Colors named on the command line.
#[derive(Clone, Copy)]
enum PaletteChoice {
    Fixed(Palette),
    /// Colors of the picture that the symbol shows.
    Picture,
}

impl FromStr for PaletteChoice {
    type Err = QoolrError;

    fn from_str(text: &str) -> Result<Self, QoolrError> {
        if text.eq_ignore_ascii_case("picture") {
            return Ok(Self::Picture);
        }
        text.parse().map(Self::Fixed)
    }
}

/// Traces the picture at `path` or, if there is no such file, the icon with that name.
fn load_mask(path: &Path) -> Result<Mask> {
    let mask = match path.to_str() {
        Some(name) if !path.is_file() => Mask::from_icon(name),
        _ => Mask::from_picture(&load_image(path)?.into_rgba8()),
    };
    mask.with_context(|| format!("cannot use {} as a mask", path.display()))
}

#[derive(Args)]
#[command(next_help_heading = "Drawing")]
struct StyleArgs {
    /// Pixels per module [default: 32, or fewer in images wider than 4096 pixels]
    #[arg(long, value_name = "PIXELS", value_parser = clap::value_parser!(u32).range(1..))]
    module_pixels: Option<u32>,
    /// Fit the image into this many pixels per side
    #[arg(long, value_name = "PIXELS", conflicts_with = "module_pixels")]
    max_pixels: Option<u32>,
    /// Border in modules
    #[arg(long, value_name = "MODULES", default_value_t = 1)]
    margin: u32,
    /// Color of the border, such as `#ffffff` [default: the lightest color of the palette]
    #[arg(long, value_name = "COLOR", value_parser = color)]
    margin_color: Option<[u8; 3]>,
    /// Outline of the modules
    #[arg(long, value_enum, default_value = "square")]
    shape: ModuleShape,
    /// Leave the background transparent (PNG and WebP only)
    #[arg(long)]
    transparent: bool,
    /// Color of the line around a masked symbol [default: the darkest color of the palette]
    #[arg(long, value_name = "COLOR", value_parser = color, requires = "mask")]
    outline_color: Option<[u8; 3]>,
    /// Width of the line around a masked symbol, at most 8
    #[arg(long, value_name = "MODULES", default_value_t = 1.0, requires = "mask")]
    outline_width: f32,
    /// Picture to put on top; transparency is respected
    #[arg(long, value_name = "IMAGE")]
    logo: Option<PathBuf>,
    /// Place of the logo
    #[arg(long, value_enum, default_value = "center", requires = "logo")]
    logo_position: LogoPosition,
    /// Percentage of the symbol to give to the logo [default: depends on the redundancy]
    #[arg(long, value_name = "PERCENT", value_parser = share, requires = "logo")]
    logo_percent: Option<Share>,
    /// Picture that shines through the whole symbol
    #[arg(long, value_name = "IMAGE")]
    backdrop: Option<PathBuf>,
    /// Opacity of the backdrop in percent
    #[arg(
        long,
        value_name = "PERCENT",
        value_parser = share,
        default_value = "25",
        requires = "backdrop"
    )]
    backdrop_percent: Share,
}

/// Pictures named on the command line.
struct Pictures {
    logo: Option<RgbaImage>,
    backdrop: Option<RgbaImage>,
}

impl StyleArgs {
    fn load_pictures(&self) -> Result<Pictures> {
        Ok(Pictures {
            logo: load_picture(self.logo.as_deref())?,
            backdrop: load_picture(self.backdrop.as_deref())?,
        })
    }

    /// Draws with the requested looks.
    fn apply<'a>(&self, drawing: Drawing<'a>, pictures: &'a Pictures) -> Drawing<'a> {
        let mut drawing = drawing
            .with_margin_modules(self.margin)
            .with_shape(self.shape);
        if let Some(pixels) = self.module_pixels {
            drawing = drawing.with_module_pixels(pixels);
        }
        if let Some(pixels) = self.max_pixels {
            drawing = drawing.with_max_pixels(pixels);
        }
        if let Some(color) = self.margin_color {
            drawing = drawing.with_margin_color(color);
        }
        drawing = drawing.with_outline_width(self.outline_width);
        if let Some(color) = self.outline_color {
            drawing = drawing.with_outline_color(color);
        }
        if let Some(picture) = &pictures.backdrop {
            drawing = drawing.with_backdrop(picture, self.backdrop_percent.0);
        }
        if let Some(picture) = &pictures.logo {
            let logo = Logo::new(picture).with_position(self.logo_position);
            drawing = drawing.with_logo(match self.logo_percent {
                Some(share) => logo.with_share(share.0),
                None => logo,
            });
        }
        drawing
    }
}

fn load_picture(path: Option<&Path>) -> Result<Option<RgbaImage>> {
    path.map(|path| Ok(load_image(path)?.into_rgba8()))
        .transpose()
}

#[derive(Args)]
struct DecodeArgs {
    /// Photos to read, or `-` for standard input
    #[arg(required = true)]
    images: Vec<PathBuf>,
    /// Combine the photos, which show the same scene, to read what no single one shows clearly
    #[arg(long)]
    burst: bool,
    /// File for the message, numbered if there are several [default: standard output]
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Save every message in this folder under the file name stored in it. Existing files stay
    #[arg(short, long, value_name = "FOLDER", conflicts_with = "output")]
    directory: Option<PathBuf>,
    /// Describe symbols and messages as JSON on standard output
    #[arg(long)]
    json: bool,
}

/// Runs the command line.
///
/// Requests for help and wrong usage end the process.
///
/// # Arguments
///
/// * `arguments` - Name of the program and what follows it.
///
/// # Returns
///
/// The exit code.
pub fn run(arguments: impl IntoIterator<Item = OsString>) -> u8 {
    let cli = Cli::parse_from(arguments);
    // This fails if a program that embeds the command line has a logger already.
    let _ = tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_target(false)
        .without_time()
        .with_ansi(io::stderr().is_terminal())
        .try_init();
    let outcome = match cli.command {
        Command::Encode(args) => encode(&args),
        Command::Decode(args) => decode(&args),
        Command::Icons { filter } => print_icons(&filter),
        Command::Capacity { palette } => print_capacity(&palette),
    };
    outcome.unwrap_or_else(|error| {
        tracing::error!("{error:#}");
        FAILURE
    })
}

fn encode(args: &EncodeArgs) -> Result<u8> {
    let output = args.output.as_deref();
    let message = match (&args.source.text, &args.source.input) {
        (Some(text), _) => Cow::Borrowed(text.as_bytes()),
        (None, Some(path)) => Cow::Owned(read(path)?),
        (None, None) => bail!("there is no message"),
    };
    let payload = args
        .description
        .describe(Payload::from(&message), args.source.input.as_deref())?;
    let picture = load_picture(args.symbol.picture.as_deref())?;
    let config = args.symbol.config(picture.as_ref())?;
    let picture = picture
        .as_ref()
        .map(|image| Picture::new(image).with_strength(args.symbol.picture_percent.0));
    let pictures = args.style.load_pictures()?;
    let progress = steps(None);
    progress.set_message(format!("encoding {} bytes", message.len()));
    let symbol = match &picture {
        Some(picture) => encode_picture(payload, &config, picture),
        None => encode_bytes(payload, &config),
    }
    .map_err(suggest)?;
    progress.set_message(match output {
        Some(path) => format!("drawing {}", path.display()),
        None => "drawing".into(),
    });
    save(
        &args.style.apply(symbol.drawing(), &pictures),
        output,
        args.style.transparent,
    )?;
    progress.finish_and_clear();
    tracing::info!(
        "{} bytes in {} modules per side, {:.0}% parity",
        message.len(),
        symbol.side_modules(),
        100.0 * symbol.parity_share()
    );
    Ok(SUCCESS)
}

/// Adds a way out to errors about the size of the message.
fn suggest(error: QoolrError) -> anyhow::Error {
    let hint = match error {
        QoolrError::PayloadTooLarge { .. } => "use more modules or less redundancy",
        QoolrError::UnsupportedSize { .. } => {
            "use 22, 28, 34, 40, or 58 to 580 modules in steps of 18"
        }
        _ => return error.into(),
    };
    anyhow!("{error}; {hint}")
}

/// Writes a drawing to a file in the format named by its extension, to standard output or
/// to the terminal.
fn save(drawing: &Drawing, path: Option<&Path>, is_transparent: bool) -> Result<()> {
    let Some(path) = path else {
        return write_stdout(drawing.to_terminal()?.as_bytes());
    };
    let is_svg = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
    if is_svg && is_transparent {
        bail!("transparent backgrounds need a .png or .webp file");
    }
    if is_svg {
        return write(path, drawing.to_svg()?.as_bytes());
    }
    let format = if is_dash(path) {
        ImageFormat::Png
    } else {
        ImageFormat::from_path(path).with_context(|| format!("cannot write {}", path.display()))?
    };
    let file = match format {
        ImageFormat::Png => drawing.to_png(is_transparent)?,
        ImageFormat::WebP => drawing.to_webp(is_transparent)?,
        ImageFormat::Jpeg => {
            tracing::warn!("JPEG is lossy and blurs colors; prefer .png, .webp or .svg");
            let mut file = Cursor::new(Vec::new());
            drawing
                .pixels(is_transparent)?
                .write_to(&mut file, format)
                .with_context(|| format!("cannot create {}", path.display()))?;
            file.into_inner()
        }
        _ => bail!("{format:?} files are not supported; use .png, .webp or .svg"),
    };
    write(path, &file)
}

/// What was read, and whether every file could be opened.
struct Readings {
    photos: Vec<PhotoReport>,
    symbols: Vec<DecodedSymbol>,
    is_intact: bool,
}

/// Reads one photo after the other. Files that cannot be opened are reported and
/// left out.
fn read_photos(paths: &[PathBuf]) -> Readings {
    let progress = steps(Some(paths.len()));
    let mut readings = Readings {
        photos: Vec::with_capacity(paths.len()),
        symbols: Vec::new(),
        is_intact: true,
    };
    for path in paths {
        progress.set_message(format!(
            "reading {}, {} symbols so far",
            path.display(),
            readings.symbols.len()
        ));
        match load_image(path) {
            Ok(image) => {
                let found = decode_all(&image, &DecodeOptions::new());
                readings.photos.push(PhotoReport::new(path, 0, &found));
                readings.symbols.extend(found.into_symbols());
            }
            Err(error) => {
                tracing::error!("{error:#}");
                readings.is_intact = false;
            }
        }
        progress.inc(1);
    }
    progress.finish_and_clear();
    readings
}

/// Reads all photos together.
fn read_burst(paths: &[PathBuf]) -> Result<Readings> {
    let progress = steps(None);
    progress.set_message(format!("reading {} photos together", paths.len()));
    let images = paths
        .iter()
        .map(|path| load_image(path))
        .collect::<Result<Vec<_>>>()?;
    let found = decode_burst(&images, &DecodeOptions::new());
    let photos = paths
        .iter()
        .enumerate()
        .map(|(photo, path)| PhotoReport::new(path, photo, &found))
        .collect();
    progress.finish_and_clear();
    Ok(Readings {
        photos,
        symbols: found.into_symbols(),
        is_intact: true,
    })
}

fn decode(args: &DecodeArgs) -> Result<u8> {
    if args.json && args.output.as_deref().is_some_and(is_dash) {
        bail!("the report already goes to standard output; name a file for the message");
    }
    let Readings {
        photos,
        symbols,
        is_intact,
    } = if args.burst {
        read_burst(&args.images)?
    } else {
        read_photos(&args.images)
    };

    let unreadable = photos
        .iter()
        .map(|photo| photo.unreadable.len())
        .sum::<usize>();
    let is_empty = symbols.is_empty() && unreadable == 0;
    let mut messages: Vec<&DecodedSymbol> = Vec::with_capacity(symbols.len());
    for symbol in &symbols {
        // Photos of the same symbol count once.
        let is_same = |other: &&DecodedSymbol| {
            other.message() == symbol.message() && other.file_name() == symbol.file_name()
        };
        if !messages.iter().any(is_same) {
            messages.push(symbol);
        }
    }
    let mut files = match &args.output {
        Some(path) if messages.len() > 1 && !is_dash(path) => (0..messages.len())
            .map(|index| numbered(path, index, messages.len()))
            .collect(),
        Some(path) if messages.len() == 1 => vec![path.clone()],
        _ => Vec::new(),
    };
    for (path, message) in files.iter().zip(&messages) {
        write(path, message.message())?;
    }
    if let Some(directory) = &args.directory {
        for message in &messages {
            files.push(save_message(directory, message)?);
        }
    }
    let mut printed = Ok(());
    if args.json {
        let report = Report {
            photos: &photos,
            messages: messages
                .iter()
                .enumerate()
                .map(|(index, message)| MessageReport::new(message, files.get(index)))
                .collect(),
        };
        write_stdout(format!("{}\n", serde_json::to_string_pretty(&report)?).as_bytes())?;
    } else if files.is_empty() {
        printed = print_messages(&messages);
        for name in messages.iter().filter_map(|message| message.file_name()) {
            tracing::info!("this is the file {name}");
        }
    } else if args.directory.is_some() {
        for file in &files {
            tracing::info!("saved {}", file.display());
        }
    }

    for photo in &photos {
        for symbol in &photo.unreadable {
            tracing::error!("{}: {}", photo.file.display(), symbol.error);
        }
    }
    printed?;
    if !is_intact {
        return Ok(FAILURE);
    }
    if is_empty {
        tracing::error!("{}", QoolrError::NotFound);
        return Ok(NOTHING_FOUND);
    }
    if messages.is_empty() || unreadable > 0 {
        return Ok(NOT_RECOVERED);
    }
    Ok(SUCCESS)
}

/// Prints one message as it is, or several with a line break after each.
fn print_messages(messages: &[&DecodedSymbol]) -> Result<()> {
    let is_terminal = io::stdout().is_terminal();
    // Control characters in a hostile message could take over the terminal.
    let is_printable = |message: &&DecodedSymbol| {
        message
            .message_text()
            .is_some_and(|text| !text.contains(|c: char| c.is_control() && !"\n\r\t".contains(c)))
    };
    if is_terminal && !messages.iter().all(is_printable) {
        bail!("the message is not plain text; save it with --output or --directory");
    }
    let separator: &[u8] = if is_terminal || messages.len() > 1 {
        b"\n"
    } else {
        b""
    };
    for message in messages {
        write_stdout(message.message())?;
        write_stdout(separator)?;
    }
    Ok(())
}

/// Everything `decode --json` prints.
#[derive(Serialize)]
struct Report<'a> {
    photos: &'a [PhotoReport],
    messages: Vec<MessageReport<'a>>,
}

#[derive(Serialize)]
struct PhotoReport {
    file: PathBuf,
    symbols: Vec<SymbolReport>,
    unreadable: Vec<UnreadableReport>,
}

#[derive(Serialize)]
struct UnreadableReport {
    corners: Corners,
    error: String,
}

#[derive(Serialize)]
struct SymbolReport {
    side_modules: usize,
    colors: usize,
    corners: Corners,
    is_mirrored: bool,
    is_negative: bool,
    misread_share: f32,
    rounds: usize,
}

#[derive(Serialize)]
struct MessageReport<'a> {
    bytes: usize,
    /// Missing if the message is not UTF-8.
    text: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_type: Option<&'a str>,
    /// Where the message was saved.
    file: Option<&'a Path>,
}

impl PhotoReport {
    /// Describes what was `found` in the photo with this number.
    fn new(file: &Path, photo: usize, found: &DecodedImage) -> Self {
        Self {
            file: file.into(),
            symbols: found
                .symbols()
                .iter()
                .filter(|symbol| symbol.photo() == photo)
                .map(SymbolReport::new)
                .collect(),
            unreadable: found
                .unreadable()
                .iter()
                .filter(|symbol| symbol.photo() == photo)
                .map(UnreadableReport::new)
                .collect(),
        }
    }
}

impl UnreadableReport {
    fn new(symbol: &UnreadableSymbol) -> Self {
        Self {
            corners: symbol.corners(),
            error: symbol.error().to_string(),
        }
    }
}

impl SymbolReport {
    fn new(symbol: &DecodedSymbol) -> Self {
        Self {
            side_modules: symbol.side_modules(),
            colors: 1 << symbol.bits_per_module(),
            corners: symbol.corners(),
            is_mirrored: symbol.is_mirrored(),
            is_negative: symbol.is_negative(),
            misread_share: symbol.misread_share(),
            rounds: symbol.rounds(),
        }
    }
}

impl<'a> MessageReport<'a> {
    fn new(symbol: &'a DecodedSymbol, file: Option<&'a PathBuf>) -> Self {
        Self {
            bytes: symbol.message().len(),
            text: symbol.message_text(),
            file_name: symbol.file_name(),
            media_type: symbol.media_type(),
            file: file.map(PathBuf::as_path),
        }
    }
}

fn print_icons(filter: &str) -> Result<u8> {
    let filter = filter.to_ascii_lowercase();
    let mut names = Mask::icon_names();
    names.retain(|name| name.contains(&filter));
    if names.is_empty() {
        bail!("no icon has {filter} in its name");
    }
    names.push(String::new());
    write_stdout(names.join("\n").as_bytes())?;
    Ok(SUCCESS)
}

fn print_capacity(palette: &Palette) -> Result<u8> {
    let levels = Redundancy::value_variants();
    let mut table = String::from("| modules |");
    for level in levels {
        let name = level
            .to_possible_value()
            .context("every level has a name")?;
        write!(table, " {:>7} |", name.get_name())?;
    }
    table.push_str("\n| ---: |");
    table.push_str(&" ---: |".repeat(levels.len()));
    for side in SIDES {
        write!(table, "\n| {side:7} |")?;
        for &level in levels {
            let bytes = capacity_bytes(side, palette.bits(), level);
            write!(table, " {bytes:7} |")?;
        }
    }
    table.push('\n');
    write_stdout(table.as_bytes())?;
    Ok(SUCCESS)
}

/// Progress on standard error; it stays hidden unless that is a terminal.
fn steps(count: Option<usize>) -> ProgressBar {
    let progress = ProgressBar::new_spinner();
    if let Some(count) = count {
        progress.set_length(count as u64);
        progress.set_style(style("{spinner} {bar:30} {pos}/{len} {msg} [{elapsed}]"));
    } else {
        progress.set_style(style("{spinner} {msg} [{elapsed}]"));
    }
    progress.enable_steady_tick(std::time::Duration::from_millis(100));
    progress
}

fn style(template: &str) -> ProgressStyle {
    ProgressStyle::with_template(template).unwrap_or_else(|_| ProgressStyle::default_spinner())
}

fn color(text: &str) -> Result<[u8; 3], &'static str> {
    parse_color(text).ok_or("colors are written like #14183c")
}

/// A percentage from 0 to 100, as a fraction.
#[derive(Clone, Copy)]
struct Share(f32);

fn share(text: &str) -> Result<Share, &'static str> {
    text.parse()
        .ok()
        .filter(|percent| (0.0..=100.0).contains(percent))
        .map(|percent: f32| Share(percent / 100.0))
        .ok_or("percentages range from 0 to 100")
}

fn is_dash(path: &Path) -> bool {
    path.as_os_str() == "-"
}

/// Saves a message in `directory` under its own name, with a number if that is taken.
fn save_message(directory: &Path, message: &DecodedSymbol) -> Result<PathBuf> {
    let name = match message.file_name() {
        // Shells run some hidden files of the home folder, so these become visible.
        Some(name) if name.starts_with('.') => name.replacen('.', "_", 1),
        Some(name) => name.into(),
        None if message.message_text().is_some() => "message.txt".into(),
        None => "message.bin".into(),
    };
    let named = directory.join(name);
    let mut path = named.clone();
    let mut copies = 0;
    loop {
        match fs::File::create_new(&path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                path = numbered(&named, copies, 1);
                copies += 1;
            }
            created => {
                created
                    .and_then(|mut file| file.write_all(message.message()))
                    .with_context(|| format!("cannot create {}", path.display()))?;
                return Ok(path);
            }
        }
    }
}

/// Inserts a one-based number, padded for `count` files, before the extension.
fn numbered(path: &Path, index: usize, count: usize) -> PathBuf {
    let digits = count.to_string().len();
    let mut name = path.file_stem().map_or_else(OsString::new, OsString::from);
    name.push(format!("_{:0digits$}", index + 1));
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    path.with_file_name(name)
}

fn read(path: &Path) -> Result<Vec<u8>> {
    if !is_dash(path) {
        return fs::read(path).with_context(|| format!("cannot read {}", path.display()));
    }
    let mut bytes = Vec::new();
    io::stdin()
        .read_to_end(&mut bytes)
        .context("cannot read standard input")?;
    Ok(bytes)
}

fn load_image(path: &Path) -> Result<DynamicImage> {
    open_image(&read(path)?).with_context(|| format!("cannot open the image {}", path.display()))
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    if is_dash(path) {
        return write_stdout(bytes);
    }
    fs::write(path, bytes).with_context(|| format!("cannot write {}", path.display()))
}

fn write_stdout(bytes: &[u8]) -> Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(bytes)?;
    stdout.flush().context("cannot write to standard output")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_padded_and_precede_the_extension() {
        let name = |path, index, count| numbered(Path::new(path), index, count);
        assert_eq!(name("a/note.txt", 0, 9), Path::new("a/note_1.txt"));
        assert_eq!(name("note.tar.gz", 8, 10), Path::new("note.tar_09.gz"));
        assert_eq!(name("note", 99, 100), Path::new("note_100"));
    }

    #[test]
    fn percentages_stay_in_range() {
        for (text, fraction) in [("0", 0.0), ("12.5", 0.125), ("100", 1.0)] {
            assert_eq!(share(text).map(|share| share.0), Ok(fraction));
        }
        for text in ["-1", "100.1", "NaN", "inf", "", "a"] {
            assert!(share(text).is_err(), "{text}");
        }
    }
}
