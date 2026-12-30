//! The command line, which the Python package also provides.

use std::borrow::Cow;
use std::env;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Cursor, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use clap::{Args, Parser, Subcommand, ValueEnum};
use console::Term;
use image::{DynamicImage, ImageError, ImageFormat, RgbaImage};
use indicatif::{ProgressBar, ProgressFinish, ProgressStyle};
use serde::Serialize;

use crate::{
    Corners, DecodeOptions, DecodedCode, DecodedImage, Drawing, ErrorCorrection, Logo,
    LogoPosition, Message, Palette, Picture, QoolrConfig, QoolrError, SIDES, Shape, SquareStyle,
    UnreadableCode, capacity_bytes, decode_all, decode_burst, encode_bytes, encode_picture,
    open_image, parse_color, side_for_footprint,
};

const SUCCESS: u8 = 0;
/// Exit code for errors that have none of their own.
const FAILURE: u8 = 1;
/// Exit code if a photo shows no code.
const NOTHING_FOUND: u8 = 3;
/// Exit code if codes were found but not every message was recovered.
const NOT_RECOVERED: u8 = 4;
/// Camera pixels per square that also suit poor photos.
const SAFE_PIXELS_PER_SQUARE: f32 = 2.4;
/// Bits per square of a palette taken from a picture.
const PICTURE_PALETTE_BITS: usize = 3;

/// Square color codes that hold kilobytes and survive photos, damage and cropping.
#[derive(Parser)]
#[command(
    name = "qoolr",
    version,
    after_help = "Run `qoolr help <COMMAND>` to list every option of a command, such as `qoolr help encode`."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Turn a file or text into a code
    Encode(Box<EncodeArgs>),
    /// Read all codes in photos
    ///
    /// Exit codes: 0 if every message was recovered, 1 for other errors, 2 for wrong usage,
    /// 3 if a photo shows no code (with --burst: if none does), 4 if a code was found but its
    /// message is damaged.
    #[command(verbatim_doc_comment)]
    Decode(DecodeArgs),
    /// List the icons for `encode --shape`
    Icons {
        /// Show only names that contain this text
        #[arg(default_value = "")]
        filter: String,
    },
    /// List the names for `encode --palette`
    Palettes {
        /// Show only names that contain this text
        #[arg(default_value = "")]
        filter: String,
    },
    /// Show how many bytes fit into each size
    Capacity {
        /// Colors, as for `encode` except `picture`
        #[arg(long, value_parser = palette, default_value = "rgb8")]
        palette: Palette,
    },
}

#[derive(Args)]
struct EncodeArgs {
    #[command(flatten)]
    source: Source,
    /// PNG, WebP or SVG file, or `-` for PNG on standard output
    /// [default: draw in the terminal, or PNG if standard output is redirected]
    #[arg(short, long)]
    output: Option<PathBuf>,
    #[command(flatten)]
    description: DescriptionArgs,
    #[command(flatten)]
    code: CodeArgs,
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
        mut message: Message<'a>,
        input: Option<&'a Path>,
    ) -> Result<Message<'a>> {
        if let Some(media_type) = &self.media_type {
            message = message.with_media_type(media_type)?;
        }
        if let Some(name) = &self.file_name {
            return Ok(message.with_file_name(name)?);
        }
        let Some(input) = input.filter(|path| !self.no_file_name && !is_dash(path)) else {
            return Ok(message);
        };
        let name = input.file_name().and_then(|name| name.to_str());
        let named = name
            .ok_or(QoolrError::InvalidFileName)
            .and_then(|name| message.clone().with_file_name(name));
        Ok(named.unwrap_or_else(|error| {
            tracing::warn!("the name of {} cannot be stored: {error}", input.display());
            message
        }))
    }
}

#[derive(Args)]
#[command(next_help_heading = "Code")]
struct CodeArgs {
    /// `rgb4`, `rgb8`, `rgb16`, another name and its number of colors (viridis8, cmyk4, ... see
    /// `qoolr palettes`), or colors such as `#14183c,#c8285a,#ff8c5a,#fff0dc`; `picture` takes 8
    /// colors from `--picture`
    #[arg(long, default_value = "rgb8")]
    palette: PaletteChoice,
    /// Minimum share of error correction
    #[arg(long, value_enum, default_value = "high")]
    error_correction: ErrorCorrection,
    /// Squares per side: 22, 28, 34, 40, or 58 to 580 in steps of 18 [default: the smallest that
    /// fits]
    #[arg(long, value_name = "SQUARES")]
    side: Option<usize>,
    /// Use the largest size that is readable when the code spans this many camera pixels
    #[arg(long, value_name = "PIXELS", conflicts_with = "side")]
    footprint: Option<f32>,
    /// Cut the code into the shape of an icon (`heart`, `cat`, `github`, ... see `qoolr icons`)
    /// or of the silhouette in a picture file
    #[arg(long, value_name = "ICON OR IMAGE")]
    shape: Option<PathBuf>,
    /// Let the squares form this picture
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

impl CodeArgs {
    fn config(&self, picture: Option<&RgbaImage>) -> Result<QoolrConfig> {
        let palette = match (&self.palette, picture) {
            (PaletteChoice::Named(palette), _) => *palette,
            (PaletteChoice::Listed(palette, listed), _) => {
                if let Some(changes) = palette.describe_changes(listed) {
                    tracing::warn!("{changes}");
                }
                *palette
            }
            (PaletteChoice::Picture, Some(picture)) => {
                Palette::from_picture(picture, PICTURE_PALETTE_BITS)?
            }
            (PaletteChoice::Picture, None) => bail!("the palette `picture` needs --picture"),
        };
        let config = QoolrConfig::new()
            .with_palette(palette)
            .with_error_correction(self.error_correction)
            .with_compression(!self.no_compression);
        let side = match self.footprint {
            Some(pixels) => Some(
                side_for_footprint(pixels, SAFE_PIXELS_PER_SQUARE)
                    .context("no code is readable at this footprint")?,
            ),
            None => self.side,
        };
        let config = match side {
            Some(side) => config.with_side(side),
            None => config,
        };
        Ok(match &self.shape {
            Some(shape) => config.with_shape(load_shape(shape)?),
            None => config,
        })
    }
}

/// Colors named on the command line.
#[derive(Clone)]
enum PaletteChoice {
    Named(Palette),
    /// Chosen from this list of colors.
    Listed(Palette, Vec<[u8; 3]>),
    /// Colors of the picture that the code shows.
    Picture,
}

impl FromStr for PaletteChoice {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        if text.eq_ignore_ascii_case("picture") {
            return Ok(Self::Picture);
        }
        let palette = palette(text)?;
        Ok(if text.contains(',') {
            Self::Listed(palette, text.split(',').filter_map(parse_color).collect())
        } else {
            Self::Named(palette)
        })
    }
}

fn palette(text: &str) -> Result<Palette, String> {
    text.parse().map_err(|error| {
        let names = Palette::names()
            .flat_map(|name| ["", "2", "4", "8", "16"].map(|colors| format!("{name}{colors}")));
        let hint = suggestion(text, names.filter(|name| name.parse::<Palette>().is_ok()));
        let hint = hint.as_deref().unwrap_or(";");
        format!("{error}{hint} `qoolr palettes` lists the names")
    })
}

/// Asks if one of the `names` that are most like `typed` was meant, unless none is close.
fn suggestion(typed: &str, names: impl IntoIterator<Item = String>) -> Option<String> {
    /// More names are no help.
    const MOST: usize = 3;
    let typed = typed.to_ascii_lowercase();
    // One wrong, missing, extra or swapped letter in three.
    let mut least = typed.chars().count() / 3;
    let mut closest = Vec::new();
    for name in names {
        let distance = strsim::osa_distance(&typed, &name.to_ascii_lowercase());
        if distance < least {
            closest.clear();
            least = distance;
        }
        if distance == least && distance > 0 {
            closest.push(name);
        }
    }
    closest.truncate(MOST);
    let last = closest.pop()?;
    let others = if closest.is_empty() {
        String::new()
    } else {
        closest.join(", ") + " or "
    };
    Some(format!("; did you mean {others}{last}?"))
}

/// Traces the picture at `path` or, if there is no such file, the icon with that name.
fn load_shape(path: &Path) -> Result<Shape> {
    let shape = match path.to_str() {
        // Names of icons have no extension, so anything else is a file that is missing.
        Some(name) if !path.is_file() && path.extension().is_none() => Shape::from_icon(name),
        _ => Shape::from_picture(&load_image(path)?.into_rgba8()),
    };
    shape
        .map_err(|error| match error {
            QoolrError::UnknownIcon { ref name } => {
                let hint = suggestion(name, Shape::icon_names());
                let hint = hint.as_deref().unwrap_or(";");
                anyhow!("{error}{hint} `qoolr icons` lists the names")
            }
            error => error.into(),
        })
        .with_context(|| format!("cannot use {} as a shape", path.display()))
}

#[derive(Args)]
#[command(next_help_heading = "Drawing")]
struct StyleArgs {
    /// Pixels per square [default: 32, or fewer in images wider than 4096 pixels]
    #[arg(long, value_name = "PIXELS", value_parser = clap::value_parser!(u32).range(1..))]
    square_pixels: Option<u32>,
    /// Fit the image into this many pixels per side
    #[arg(long, value_name = "PIXELS", conflicts_with = "square_pixels")]
    max_pixels: Option<u32>,
    /// Margin around the code in squares
    #[arg(long, value_name = "SQUARES", default_value_t = 1)]
    margin: u32,
    /// Color behind and around the squares, such as `#ffffff` [default: the lightest of the palette]
    #[arg(long, value_name = "COLOR", value_parser = color)]
    background: Option<[u8; 3]>,
    /// How each square is drawn
    #[arg(long, value_enum, default_value = "solid")]
    square_style: SquareStyle,
    /// Leave the background around the code transparent
    #[arg(long)]
    transparent: bool,
    /// Draw a line in this color around a shaped code [default: the darkest or lightest of the
    /// palette, whichever is less like the background]
    #[arg(long, value_name = "COLOR", value_parser = color, requires = "shape")]
    outline_color: Option<[u8; 3]>,
    /// Draw a line of this width around a shaped code, at most 8 [default: 1 with
    /// `--outline-color`, otherwise 0]
    #[arg(long, value_name = "SQUARES", requires = "shape")]
    outline_width: Option<f32>,
    /// Picture to put on top; transparency is respected
    #[arg(long, value_name = "IMAGE")]
    logo: Option<PathBuf>,
    /// Place of the logo
    #[arg(long, value_enum, default_value = "center", requires = "logo")]
    logo_position: LogoPosition,
    /// Percentage of the code to give to the logo [default: depends on the error correction]
    #[arg(long, value_name = "PERCENT", value_parser = share, requires = "logo")]
    logo_percent: Option<Share>,
    /// Picture that shines through the whole code
    #[arg(long, value_name = "IMAGE")]
    watermark: Option<PathBuf>,
    /// Opacity of the watermark in percent
    #[arg(
        long,
        value_name = "PERCENT",
        value_parser = share,
        default_value = "25",
        requires = "watermark"
    )]
    watermark_percent: Share,
}

/// Pictures named on the command line.
struct Pictures {
    logo: Option<RgbaImage>,
    watermark: Option<RgbaImage>,
}

impl StyleArgs {
    fn load_pictures(&self) -> Result<Pictures> {
        Ok(Pictures {
            logo: load_picture(self.logo.as_deref())?,
            watermark: load_picture(self.watermark.as_deref())?,
        })
    }

    /// Draws with the requested looks.
    fn apply<'a>(&self, drawing: Drawing<'a>, pictures: &'a Pictures) -> Drawing<'a> {
        let mut drawing = drawing
            .with_margin(self.margin)
            .with_square_style(self.square_style);
        if let Some(pixels) = self.square_pixels {
            drawing = drawing.with_square_pixels(pixels);
        }
        if let Some(pixels) = self.max_pixels {
            drawing = drawing.with_max_pixels(pixels);
        }
        if let Some(color) = self.background {
            drawing = drawing.with_background(color);
        }
        if let Some(squares) = self.outline_width {
            drawing = drawing.with_outline_width(squares);
        }
        if let Some(color) = self.outline_color {
            drawing = drawing.with_outline_color(color);
        }
        if let Some(picture) = &pictures.watermark {
            drawing = drawing.with_watermark(picture, self.watermark_percent.0);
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
    /// Photos to read (PNG, JPEG or WebP), or `-` for standard input
    #[arg(required = true)]
    images: Vec<PathBuf>,
    /// Combine the photos, which show the same scene, to read what no single one shows clearly
    #[arg(long)]
    burst: bool,
    /// File for the message; use --directory for several [default: standard output]
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Save every message in this folder under the file name stored in it. Existing files stay
    #[arg(short, long, value_name = "FOLDER", conflicts_with = "output")]
    directory: Option<PathBuf>,
    /// Describe codes and messages as JSON on standard output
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
        .with_ansi(
            io::stderr().is_terminal() && env::var_os("NO_COLOR").is_none_or(|no| no.is_empty()),
        )
        .try_init();
    let outcome = match cli.command {
        Command::Encode(args) => encode(&args),
        Command::Decode(args) => decode(&args),
        Command::Icons { filter } => print_names("icon", Shape::icon_names(), &filter),
        Command::Palettes { filter } => print_names("palette", Palette::names().collect(), &filter),
        Command::Capacity { palette } => print_capacity(&palette),
    };
    outcome.unwrap_or_else(|error| {
        tracing::error!("{error:#}");
        FAILURE
    })
}

fn encode(args: &EncodeArgs) -> Result<u8> {
    let output = args.output.as_deref();
    let inputs = [
        &args.source.input,
        &args.code.shape,
        &args.code.picture,
        &args.style.logo,
        &args.style.watermark,
    ];
    keep_inputs(inputs.into_iter().flatten(), output)?;
    let content = match (&args.source.text, &args.source.input) {
        (Some(text), _) => Cow::Borrowed(text.as_bytes()),
        (None, Some(path)) => Cow::Owned(read(path)?),
        (None, None) => bail!("there is no message"),
    };
    let message = args
        .description
        .describe(Message::from(&content), args.source.input.as_deref())?;
    let picture = load_picture(args.code.picture.as_deref())?;
    let config = args.code.config(picture.as_ref())?;
    let picture = picture
        .as_ref()
        .map(|image| Picture::new(image).with_strength(args.code.picture_percent.0));
    let pictures = args.style.load_pictures()?;
    let progress = steps(None);
    progress.set_message(format!("encoding {} bytes", content.len()));
    let code = match &picture {
        Some(picture) => encode_picture(message, &config, picture),
        None => encode_bytes(message, &config),
    }
    .map_err(suggest)?;
    match output {
        Some(path) => progress.set_message(format!("drawing {}", path.display())),
        // In a terminal, it would mix with the drawing.
        None => progress.finish_and_clear(),
    }
    save(
        &args.style.apply(code.drawing(), &pictures),
        output,
        args.style.transparent,
    )?;
    progress.finish_and_clear();
    let saved = output
        .filter(|path| !is_dash(path))
        .map_or_else(String::new, |path| format!("saved {}: ", path.display()));
    tracing::info!(
        "{saved}{} bytes in {} squares per side, {:.0}% error correction",
        content.len(),
        code.side(),
        100.0 * code.error_correction_share()
    );
    Ok(SUCCESS)
}

/// Makes sure that writing `output` does not destroy one of the `inputs`.
fn keep_inputs<'a>(
    inputs: impl IntoIterator<Item = &'a PathBuf>,
    output: Option<&Path>,
) -> Result<()> {
    let Some(target) = output.and_then(|output| output.canonicalize().ok()) else {
        return Ok(());
    };
    let is_target = |input: &&PathBuf| input.canonicalize().is_ok_and(|input| input == target);
    // Devices such as /dev/null keep nothing.
    if target.is_file()
        && let Some(input) = inputs.into_iter().find(is_target)
    {
        bail!(
            "{} is an input and would be replaced; name another output",
            input.display()
        );
    }
    Ok(())
}

/// Adds a way out to errors about the size of the message.
fn suggest(error: QoolrError) -> anyhow::Error {
    // The largest size in 16 colors.
    let most = capacity_bytes(SIDES[SIDES.len() - 1], 4, ErrorCorrection::Low);
    let hint = match error {
        QoolrError::MessageTooLong { length, .. } if length > most => {
            "no code holds this much, so split the message"
        }
        QoolrError::MessageTooLong { .. } => {
            "use more squares, less error correction or a palette with more colors"
        }
        QoolrError::UnsupportedSize { .. } => {
            "use 22, 28, 34, 40, or 58 to 580 squares in steps of 18"
        }
        _ => return error.into(),
    };
    anyhow!("{error}; {hint}")
}

/// Writes a drawing to a file in the format named by its extension, to standard output or
/// to the terminal.
fn save(drawing: &Drawing, path: Option<&Path>, is_transparent: bool) -> Result<()> {
    let terminal = Some(Term::stdout()).filter(Term::is_term);
    let path = match (path, terminal) {
        (None, Some(terminal)) => return draw_in(&terminal, drawing),
        (Some(path), Some(_)) if is_dash(path) => {
            bail!("PNG files cannot be shown in a terminal; redirect the output or name a file")
        }
        (path, _) => path.unwrap_or(Path::new("-")),
    };
    let is_svg = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
    if is_svg {
        return write(path, drawing.to_svg(is_transparent)?.as_bytes());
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

/// Draws in `terminal`, unless its lines are too short. Broken lines could not be read.
fn draw_in(terminal: &Term, drawing: &Drawing) -> Result<()> {
    let text = drawing.to_terminal()?;
    let needed = text
        .lines()
        .next()
        .map_or(0, |line| line.matches('\u{2580}').count());
    if let Some((_, columns)) = terminal.size_checked()
        && usize::from(columns) < needed
    {
        bail!(
            "this code needs {needed} columns and the terminal has {columns}; widen it or save \
             the code with --output code.png"
        );
    }
    write_stdout(text.as_bytes())
}

/// What was read, and whether every file could be opened.
struct Readings {
    photos: Vec<PhotoReport>,
    codes: Vec<DecodedCode>,
    is_intact: bool,
}

/// Reads one photo after the other. Files that cannot be opened are reported and
/// left out.
fn read_photos(paths: &[PathBuf]) -> Readings {
    let progress = steps(Some(paths.len()));
    let mut readings = Readings {
        photos: Vec::with_capacity(paths.len()),
        codes: Vec::new(),
        is_intact: true,
    };
    for path in paths {
        progress.set_message(format!(
            "reading {}, {} codes so far",
            path.display(),
            readings.codes.len()
        ));
        match load_image(path) {
            Ok(image) => {
                let found = decode_all(&image, &DecodeOptions::new());
                readings.photos.push(PhotoReport::new(path, 0, &found));
                readings.codes.extend(found.into_codes());
            }
            Err(error) => {
                progress.suspend(|| tracing::error!("{error:#}"));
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
        codes: found.into_codes(),
        is_intact: true,
    })
}

fn decode(args: &DecodeArgs) -> Result<u8> {
    if args.json && args.output.as_deref().is_some_and(is_dash) {
        bail!("the report already goes to standard output; name a file for the message");
    }
    keep_inputs(&args.images, args.output.as_deref())?;
    let Readings {
        photos,
        codes,
        mut is_intact,
    } = if args.burst {
        read_burst(&args.images)?
    } else {
        read_photos(&args.images)
    };

    let unreadable = photos
        .iter()
        .map(|photo| photo.unreadable.len())
        .sum::<usize>();
    let mut messages: Vec<&DecodedCode> = Vec::with_capacity(codes.len());
    for code in &codes {
        // Photos of the same code count once.
        let is_same = |other: &&DecodedCode| {
            other.message() == code.message() && other.file_name() == code.file_name()
        };
        if !messages.iter().any(is_same) {
            messages.push(code);
        }
    }
    let mut files: Vec<Option<PathBuf>> = match &args.output {
        Some(path) if messages.len() > 1 && !is_dash(path) => bail!(
            "there are {} messages for the one file {}; save them in a folder with --directory",
            messages.len(),
            path.display()
        ),
        Some(path) if messages.len() == 1 && !is_dash(path) => {
            write(path, messages[0].message())?;
            vec![Some(path.clone())]
        }
        _ => Vec::new(),
    };
    if let Some(directory) = &args.directory {
        for message in &messages {
            let saved = save_message(directory, message);
            files.push(saved.inspect_err(|error| tracing::error!("{error:#}")).ok());
        }
        is_intact &= files.iter().all(Option::is_some);
    }
    let mut printed = Ok(());
    if args.json {
        let report = Report {
            photos: &photos,
            messages: messages
                .iter()
                .enumerate()
                .map(|(index, message)| {
                    MessageReport::new(message, files.get(index).cloned().flatten())
                })
                .collect(),
        };
        write_stdout(format!("{}\n", serde_json::to_string_pretty(&report)?).as_bytes())?;
    } else if files.is_empty() {
        printed = print_messages(&messages);
        let names = messages.iter().filter_map(|message| message.file_name());
        match names.collect::<Vec<_>>().as_slice() {
            [] => {}
            [name] => tracing::info!(
                "the message is a file named {name}; use --directory to save it under that name"
            ),
            names => tracing::info!(
                "the messages are files named {}; use --directory to save them under these names",
                names.join(", ")
            ),
        }
    } else {
        for (file, message) in files.iter().zip(&messages) {
            let Some(file) = file else { continue };
            let stored = message.file_name().filter(|name| !file.ends_with(name));
            let note = stored.map_or_else(String::new, |name| {
                format!("; its name in the code is {name}")
            });
            tracing::info!("saved {}{note}", file.display());
        }
    }

    for photo in &photos {
        for code in &photo.unreadable {
            tracing::error!("{}: {}", shown(&photo.file), code.error);
        }
    }
    // Photos of a burst only have to show something together.
    let is_blank = if args.burst {
        let is_blank = codes.is_empty() && unreadable == 0;
        if is_blank {
            tracing::error!("{}", QoolrError::NotFound);
        }
        is_blank
    } else {
        let blank = photos.iter().filter(|photo| photo.is_blank());
        blank
            .inspect(|photo| tracing::error!("{}: {}", shown(&photo.file), QoolrError::NotFound))
            .count()
            > 0
    };
    printed?;
    Ok(match (is_intact, unreadable, is_blank) {
        (false, ..) => FAILURE,
        (true, 1.., _) => NOT_RECOVERED,
        (true, 0, true) => NOTHING_FOUND,
        (true, 0, false) => SUCCESS,
    })
}

/// Prints one message as it is. Several are only shown in a terminal, each on its own line,
/// because files and programs could not tell where one ends.
fn print_messages(messages: &[&DecodedCode]) -> Result<()> {
    let is_terminal = io::stdout().is_terminal();
    // Control characters in a hostile message could take over the terminal.
    let is_printable = |message: &&DecodedCode| {
        message
            .message_text()
            .is_some_and(|text| !text.contains(|c: char| c.is_control() && !"\n\r\t".contains(c)))
    };
    if is_terminal && !messages.iter().all(is_printable) {
        bail!("the message is not plain text; save it with --output or --directory");
    }
    if !is_terminal && messages.len() > 1 {
        bail!(
            "{} messages would run together; save them in a folder with --directory, or list them \
             with --json",
            messages.len()
        );
    }
    let separator: &[u8] = if is_terminal { b"\n" } else { b"" };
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
    codes: Vec<CodeReport>,
    unreadable: Vec<UnreadableReport>,
}

#[derive(Serialize)]
struct UnreadableReport {
    corners: Corners,
    error: String,
}

#[derive(Serialize)]
struct CodeReport {
    side: usize,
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
    /// The message if it is not UTF-8.
    #[serde(skip_serializing_if = "Option::is_none")]
    base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_type: Option<&'a str>,
    /// Where the message was saved.
    file: Option<PathBuf>,
}

impl PhotoReport {
    /// Describes what was `found` in the photo with this number.
    fn new(file: &Path, photo: usize, found: &DecodedImage) -> Self {
        Self {
            file: file.into(),
            codes: found
                .codes()
                .iter()
                .filter(|code| code.photo() == photo)
                .map(CodeReport::new)
                .collect(),
            unreadable: found
                .unreadable()
                .iter()
                .filter(|code| code.photo() == photo)
                .map(UnreadableReport::new)
                .collect(),
        }
    }
}

impl PhotoReport {
    fn is_blank(&self) -> bool {
        self.codes.is_empty() && self.unreadable.is_empty()
    }
}

impl UnreadableReport {
    fn new(code: &UnreadableCode) -> Self {
        Self {
            corners: code.corners(),
            error: code.error().to_string(),
        }
    }
}

impl CodeReport {
    fn new(code: &DecodedCode) -> Self {
        Self {
            side: code.side(),
            colors: 1 << code.bits_per_square(),
            corners: code.corners(),
            is_mirrored: code.is_mirrored(),
            is_negative: code.is_negative(),
            misread_share: code.misread_share(),
            rounds: code.rounds(),
        }
    }
}

impl<'a> MessageReport<'a> {
    fn new(code: &'a DecodedCode, file: Option<PathBuf>) -> Self {
        Self {
            bytes: code.message().len(),
            text: code.message_text(),
            base64: code
                .message_text()
                .is_none()
                .then(|| BASE64.encode(code.message())),
            file_name: code.file_name(),
            media_type: code.media_type(),
            file,
        }
    }
}

/// Prints the names that contain `filter`, one per line. `kind` says what they name.
fn print_names(kind: &str, mut names: Vec<String>, filter: &str) -> Result<u8> {
    let filter = filter.to_ascii_lowercase();
    if !names.iter().any(|name| name.contains(&filter)) {
        bail!(
            "no {kind} has {filter} in its name{}",
            suggestion(&filter, names).unwrap_or_default()
        );
    }
    names.retain(|name| name.contains(&filter));
    names.push(String::new());
    write_stdout(names.join("\n").as_bytes())?;
    Ok(SUCCESS)
}

fn print_capacity(palette: &Palette) -> Result<u8> {
    let levels = ErrorCorrection::value_variants();
    let mut table = String::from("| squares |");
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
    // Errors must not leave it on the screen.
    let progress = ProgressBar::new_spinner().with_finish(ProgressFinish::AndClear);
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

/// What to call an input in messages.
fn shown(path: &Path) -> Cow<'_, str> {
    if is_dash(path) {
        "standard input".into()
    } else {
        path.to_string_lossy()
    }
}

/// Saves a message in `directory` under its own name, with a number if that is taken.
fn save_message(directory: &Path, message: &DecodedCode) -> Result<PathBuf> {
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
                copies += 1;
                path = numbered(&named, copies);
            }
            created => {
                created
                    .and_then(|mut file| {
                        file.write_all(message.message()).inspect_err(|_| {
                            // A part of the file would look like a success.
                            let _ = fs::remove_file(&path);
                        })
                    })
                    .with_context(|| format!("cannot create {}", path.display()))?;
                return Ok(path);
            }
        }
    }
}

/// Inserts a number before the extension.
fn numbered(path: &Path, number: usize) -> PathBuf {
    let mut name = path.file_stem().map_or_else(OsString::new, OsString::from);
    name.push(format!("_{number}"));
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
    open_image(&read(path)?)
        .map_err(|error| match error {
            ImageError::Unsupported(_) => anyhow!(
                "it is not a PNG, JPEG or WebP file; convert others first, such as HEIC and PDF"
            ),
            error => error.into(),
        })
        .with_context(|| format!("cannot open the image {}", shown(path)))
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    if is_dash(path) {
        return write_stdout(bytes);
    }
    replace(path, bytes).with_context(|| format!("cannot write {}", path.display()))
}

/// Writes a file so that errors, such as a full disk, leave an existing one as it was.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let Ok(target) = path.canonicalize() else {
        return fs::write(path, bytes).inspect_err(|_| {
            // A part of the file would look like a success.
            let _ = fs::remove_file(path);
        });
    };
    let permissions = fs::metadata(&target)?.permissions();
    if !target.is_file() || permissions.readonly() {
        return fs::write(target, bytes);
    }
    let mut name = OsString::from(".");
    name.push(target.file_name().unwrap_or_default());
    name.push(format!(".{}", std::process::id()));
    let draft = target.with_file_name(name);
    match fs::File::create_new(&draft) {
        // The folder may be read-only although the file is not.
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            return fs::write(target, bytes);
        }
        created => created?,
    }
    .write_all(bytes)
    .and_then(|()| fs::set_permissions(&draft, permissions))
    .and_then(|()| fs::rename(&draft, &target))
    .inspect_err(|_| {
        let _ = fs::remove_file(&draft);
    })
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
    fn numbers_precede_the_extension() {
        let name = |path, number| numbered(Path::new(path), number);
        assert_eq!(name("a/note.txt", 1), Path::new("a/note_1.txt"));
        assert_eq!(name("note.tar.gz", 9), Path::new("note.tar_9.gz"));
        assert_eq!(name("note", 100), Path::new("note_100"));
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
