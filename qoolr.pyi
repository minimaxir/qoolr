"""Square color codes that hold kilobytes and survive photos, damage and cropping."""

from collections.abc import Sequence
from os import PathLike
from typing import Literal, TypeAlias, final

from numpy import uint8
from numpy.typing import NDArray
from PIL.Image import Image

__all__ = [
    "Code",
    "DecodedCode",
    "DecodedImage",
    "Logo",
    "MessageTooLongError",
    "NotFoundError",
    "Palette",
    "Picture",
    "QoolrConfig",
    "QoolrError",
    "Shape",
    "Style",
    "UnreadableCode",
    "UnreadableError",
    "Watermark",
    "__version__",
    "capacity_bytes",
    "decode",
    "decode_all",
    "decode_burst",
    "encode",
    "side_for_footprint",
]

__version__: str

_ErrorCorrection: TypeAlias = Literal["low", "medium", "high", "extreme"]
_SquareStyle: TypeAlias = Literal["solid", "fluid", "dots", "rounded", "diamonds"]
_LogoPosition: TypeAlias = Literal["center", "top-left", "top-right", "bottom-left", "bottom-right"]
_IconStyle: TypeAlias = Literal["solid", "regular", "brands"]
_Color: TypeAlias = str | tuple[int, int, int]
_Corners: TypeAlias = list[tuple[float, float]]
_Path: TypeAlias = str | PathLike[str]
_File: TypeAlias = _Path | bytes | bytearray
# Arrays hold 8-bit pixels: (height, width) or (height, width, channels) in RGB or RGBA order.
_Image: TypeAlias = _File | Image | NDArray[uint8]

class QoolrError(Exception):
    """A code could not be created or read."""

class MessageTooLongError(QoolrError):
    """The message does not fit in the requested or largest code."""

class NotFoundError(QoolrError):
    """No code was found in the image."""

class UnreadableError(QoolrError):
    """A code was found, but too much of it was damaged to recover the message."""

@final
class Palette:
    """Colors used to draw a code.

    Args:
        name: One of `Palette.names()`, optionally followed by the number of colors as in
            "viridis4", or a list of colors such as "#14183c,#c8285a,#ff8c5a,#fff0dc", which is
            treated as by `from_colors`.

    Raises:
        QoolrError: There is no such palette, or its colors are too similar.
    """

    def __new__(cls, name: str) -> Palette: ...
    @staticmethod
    def from_colors(colors: Sequence[_Color]) -> Palette:
        """Uses the given colors in any order. Repeated ones count once.

        Of other numbers than 2, 4, 8 or 16 colors, the most distinguishable are used, and without
        enough contrast the darkest becomes darker and the lightest lighter. Either causes a
        `UserWarning` that lists the colors of the code.

        Raises:
            QoolrError: There are too few or too many colors, or they are too similar.
        """
    @staticmethod
    def from_stops(stops: Sequence[_Color], bits: int = 3) -> Palette:
        """Picks the most distinguishable `2 ** bits` colors of a gradient through `stops`.

        Without enough contrast the darkest color becomes darker and the lightest lighter. `colors`
        has the result.

        Raises:
            QoolrError: `bits` is not between 1 and 4, or the stops are too few or too similar.
        """
    @staticmethod
    def from_picture(image: _Image, bits: int = 3) -> Palette:
        """Picks the most distinguishable `2 ** bits` colors of `image`, for codes that show it.

        Raises:
            QoolrError: `bits` is not between 1 and 4, or the image has too few colors.
        """
    @staticmethod
    def names() -> list[str]:
        """Names of all palettes."""
    @property
    def bits(self) -> int:
        """Bits stored in each square."""
    @property
    def colors(self) -> list[tuple[int, int, int]]:
        """Red, green and blue of every color."""
    def __eq__(self, other: object, /) -> bool: ...
    def __ne__(self, other: object, /) -> bool: ...

@final
class Shape:
    """A shape that codes are cut into.

    Args:
        icon: Name of a Font Awesome Free icon, which the package `icon-to-image` draws. Compact
            ones such as "heart", "cat", "cloud" or "github" keep the code small.
        rotate: Clockwise rotation in degrees.
        style: "solid", "regular" or "brands", by default the usual style of the icon.

    Raises:
        ValueError: There is no such icon, or the rotation is not finite.
    """

    def __new__(
        cls, icon: str, *, rotate: float = 0.0, style: _IconStyle | None = None
    ) -> Shape: ...
    @staticmethod
    def from_picture(image: _Image) -> Shape:
        """Traces a silhouette: what is not transparent or, without transparency, what is dark.

        Raises:
            QoolrError: The image shows no silhouette.
        """
    @staticmethod
    def icon_names() -> list[str]:
        """Names of all icons, in alphabetical order."""
    def __eq__(self, other: object, /) -> bool: ...
    def __ne__(self, other: object, /) -> bool: ...

@final
class Picture:
    """An image that the squares of a code form.

    Args:
        image: What the code shows.
        strength: How far colors may move toward the image, from 0 to 1. More makes the image
            smoother and the code harder to read from afar.
    """

    def __new__(cls, image: _Image, *, strength: float = 0.5) -> Picture: ...

@final
class Logo:
    """A picture to put on top of a code. The error correction fills in what it hides.

    Args:
        image: The picture. Its transparent parts hide nothing.
        position: "center", "top-left", "top-right", "bottom-left" or "bottom-right".
        share: Share of the squares that the logo may replace, from 0 to 1. By default it depends
            on the error correction.
    """

    def __new__(
        cls, image: _Image, *, position: _LogoPosition = "center", share: float | None = None
    ) -> Logo: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __ne__(self, other: object, /) -> bool: ...

@final
class Watermark:
    """A picture that shines through the whole code without hiding any square.

    Args:
        image: The picture. It is cut to the proportions of the drawing.
        opacity: From 0 (invisible) to 1. Up to 0.25 is harmless in ordinary photos.
    """

    def __new__(cls, image: _Image, *, opacity: float = 0.25) -> Watermark: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __ne__(self, other: object, /) -> bool: ...

@final
class QoolrConfig:
    """Settings for creating a code.

    Args:
        side: Squares per side: 22, 28, 34, 40, or 58 to 580 in steps of 18. By default the
            smallest code that fits is chosen.
        error_correction: Minimum share of error correction: "low", "medium", "high" or "extreme".
        palette: A palette or its name.
        shape: Shape that the code is cut into, or the name of an icon.
        compression: Compress the message where that saves space.
    """

    def __new__(
        cls,
        *,
        side: int | None = None,
        error_correction: _ErrorCorrection = "high",
        palette: Palette | str = "rgb8",
        shape: Shape | str | None = None,
        compression: bool = True,
    ) -> QoolrConfig: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __ne__(self, other: object, /) -> bool: ...

@final
class Style:
    """Settings for drawing. Colors are text such as "#14183c" or tuples of red, green and blue.

    Args:
        square_style: How each square is drawn: "solid", "fluid", "dots", "rounded" or "diamonds".
        square_pixels: Size of one square in pixels, by default 32, or fewer if the image
            would be wider than 4096 pixels.
        max_pixels: Largest side of the image in pixels, instead of `square_pixels`.
        margin: Border in squares, by default 1. Without one, codes with 16 colors or
            few pixels per square can become unreadable.
        background: Color behind the squares, by default the lightest of the palette.
        outline_color: Color of a line around a shaped code, by default the darkest or lightest
            of the palette, whichever is less like the background.
        outline_width: Width of that line in squares, at most 8. By default 1 if `outline_color` is
            given, or else 0, which leaves it out.
        logo: Picture on top of the code.
        watermark: Picture that shines through the code.

    Raises:
        ValueError: A number is out of range, or both `square_pixels` and `max_pixels` are given.
    """

    def __new__(
        cls,
        *,
        square_style: _SquareStyle = "solid",
        square_pixels: int | None = None,
        max_pixels: int | None = None,
        margin: int | None = None,
        background: _Color | None = None,
        outline_color: _Color | None = None,
        outline_width: float | None = None,
        logo: Logo | None = None,
        watermark: Watermark | None = None,
    ) -> Style: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __ne__(self, other: object, /) -> bool: ...

@final
class Code:
    """An encoded code, which can be drawn at any scale."""

    @property
    def side(self) -> int:
        """Squares per side, without margin."""
    @property
    def error_correction_share(self) -> float:
        """Share of the code that is error correction, from 0 to 1."""
    @property
    def palette(self) -> Palette:
        """Colors the code is drawn in."""
    def to_pil(self, style: Style | None = None, *, transparent: bool = False) -> Image:
        """Draws a Pillow image. This needs the package `pillow`.

        Args:
            style: Settings for drawing.
            transparent: Leave the background around the code transparent.

        Raises:
            QoolrError: The image would be too large or too small, or the logo, watermark, shape or
                picture would make the code unreadable.
        """
    def to_png(self, style: Style | None = None, *, transparent: bool = False) -> bytes:
        """Creates the content of a PNG file.

        Args:
            style: Settings for drawing.
            transparent: Leave the background around the code transparent.

        Raises:
            QoolrError: As for `to_pil`.
        """
    def to_svg(self, style: Style | None = None, *, transparent: bool = False) -> str:
        """Creates a compact SVG document with one unit per square.

        Args:
            style: Settings for drawing.
            transparent: Leave the background around the code transparent.

        Raises:
            QoolrError: As for `to_pil`.
        """
    def to_terminal(self, style: Style | None = None) -> str:
        """Creates text for terminals with 24-bit color. Only the margin of the style applies.

        Args:
            style: Settings for drawing.

        Raises:
            QoolrError: The margin is unreasonably wide.
        """
    def save(self, path: _Path, style: Style | None = None, *, transparent: bool = False) -> None:
        """Writes a PNG, WebP or SVG file, depending on the extension of `path`.

        Args:
            path: File to create or replace.
            style: Settings for drawing.
            transparent: Leave the background around the code transparent.

        Raises:
            ValueError: The extension is not supported.
            OSError: The file cannot be written.
            QoolrError: As for `to_pil`.
        """
    def _repr_png_(self) -> bytes:
        """Shows the drawing in notebooks."""

@final
class DecodedCode:
    """A code recovered from a photo."""

    @property
    def message(self) -> bytes:
        """The message."""
    @property
    def text(self) -> str | None:
        """The message as text, or None if it is not valid UTF-8. Treat it as untrusted input."""
    @property
    def file_name(self) -> str | None:
        """Name of the file that the message holds, or None. It contains no folders, but anyone can
        choose it, so do not let it replace an existing file.
        """
    @property
    def media_type(self) -> str | None:
        """What the maker says the message is, such as "application/json", or None."""
    @property
    def photo(self) -> int:
        """Zero-based number of the photo in which the code was found."""
    @property
    def side(self) -> int:
        """Squares per side of the code, without margin."""
    @property
    def bits_per_square(self) -> int:
        """Bits stored in each square."""
    @property
    def corners(self) -> _Corners:
        """Corners in photo pixels as (x, y), clockwise from the code's own top left."""
    @property
    def is_mirrored(self) -> bool:
        """True if the code was seen as its mirror image."""
    @property
    def is_negative(self) -> bool:
        """True if dark and light were swapped."""
    @property
    def misread_share(self) -> float:
        """Share of bits that were misread before error correction, from 0 to 0.5."""
    @property
    def rounds(self) -> int:
        """Times the photo was read before the content came out intact."""
    def __eq__(self, other: object, /) -> bool: ...
    def __ne__(self, other: object, /) -> bool: ...

@final
class UnreadableCode:
    """A place where a code was located but could not be read."""

    @property
    def photo(self) -> int:
        """Zero-based number of the photo."""
    @property
    def corners(self) -> _Corners:
        """Corners in photo pixels as (x, y)."""
    @property
    def error(self) -> QoolrError:
        """The reason, as an exception that was not raised."""

@final
class DecodedImage:
    """Everything found in one or more photos."""

    @property
    def codes(self) -> list[DecodedCode]:
        """All codes that were read, in reading order."""
    @property
    def unreadable(self) -> list[UnreadableCode]:
        """Places where a code was located but could not be read."""

def encode(
    message: str | bytes | bytearray,
    config: QoolrConfig | None = None,
    *,
    file_name: str | None = None,
    media_type: str | None = None,
    picture: Picture | None = None,
) -> Code:
    """Encodes a message in a code.

    Args:
        message: Any text or bytes.
        config: Settings of the code.
        file_name: Name that readers save the message under, for example "notes.txt".
        media_type: Kind of content, for example "application/json".
        picture: Image that the squares form. The shorter the message, the clearer it is.

    Raises:
        MessageTooLongError: The message does not fit.
        QoolrError: The settings are not supported, or the name or type is not valid.
    """

def decode(image: _Image, *, max_message_bytes: int | None = None) -> DecodedCode:
    """Reads one code. The first one found counts if there are several.

    Args:
        image: A path, the bytes of an image file, an array of 8-bit pixels with shape (height,
            width) or (height, width, channels) in RGB or RGBA order, or a Pillow image. Files are
            turned upright as their EXIF data says, and corners refer to the upright photo.
        max_message_bytes: Refuse messages that decompress to more bytes, by default 64 MiB. Set
            this to the longest message you expect if photos come from strangers.

    Raises:
        NotFoundError: The image shows no code.
        UnreadableError: The code is too damaged.
        QoolrError: The message is too long or its content invalid.
        OSError: The file cannot be read.
        ValueError: The file is not an image.
    """

def decode_all(
    image: _Image, *, max_codes: int | None = None, max_message_bytes: int | None = None
) -> DecodedImage:
    """Reads every code in a photo.

    Args:
        image: As for `decode`.
        max_codes: Stop once this many codes were read, by default 256.
        max_message_bytes: As for `decode`.

    Raises:
        OSError: The file cannot be read.
        ValueError: The file is not an image.
    """

def decode_burst(
    images: Sequence[_Image],
    *,
    max_codes: int | None = None,
    max_message_bytes: int | None = None,
) -> DecodedImage:
    """Reads every code in several photos of the same scene, also those that no single photo shows
    well enough.

    Args:
        images: The photos, each as for `decode`.
        max_codes: As for `decode_all`.
        max_message_bytes: As for `decode`.

    Raises:
        OSError: A file cannot be read.
        ValueError: A file is not an image.
    """

def capacity_bytes(side: int, *, bits: int = 3, error_correction: _ErrorCorrection = "high") -> int:
    """Largest message of one code in bytes, after compression.

    Args:
        side: Squares per side.
        bits: Bits per square, for example 3 for a palette of 8 colors.
        error_correction: Minimum share of error correction.

    Returns:
        The number of bytes, or zero for unsupported combinations.
    """

def side_for_footprint(camera_pixels: float, *, pixels_per_square: float = 2.4) -> int | None:
    """Squares per side of the largest code that is readable at `camera_pixels` pixels of the photo.

    Args:
        camera_pixels: Width of the code in the photo, without margin.
        pixels_per_square: At least 2.05 for ordinary photos and 2.4 for poor ones.

    Returns:
        A number for `QoolrConfig`, or None if the footprint is too small for any code.
    """
