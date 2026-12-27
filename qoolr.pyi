"""Square color codes that hold kilobytes and survive photos, damage and cropping."""

from collections.abc import Sequence
from os import PathLike
from typing import Literal, TypeAlias, final

from numpy import uint8
from numpy.typing import NDArray
from PIL.Image import Image
from typing_extensions import Buffer

__all__ = [
    "Backdrop",
    "DecodedImage",
    "DecodedSymbol",
    "Logo",
    "Mask",
    "NotFoundError",
    "Palette",
    "PayloadTooLargeError",
    "Picture",
    "QoolrConfig",
    "QoolrError",
    "Style",
    "Symbol",
    "UnreadableError",
    "UnreadableSymbol",
    "capacity_bytes",
    "decode",
    "decode_all",
    "decode_burst",
    "encode",
    "side_for_footprint",
]

_Redundancy: TypeAlias = Literal["low", "medium", "high", "extreme"]
_ModuleShape: TypeAlias = Literal["square", "fluid", "dots", "tiles", "diamonds"]
_LogoPosition: TypeAlias = Literal["center", "top-left", "top-right", "bottom-left", "bottom-right"]
_IconStyle: TypeAlias = Literal["solid", "regular", "brands"]
_Color: TypeAlias = str | tuple[int, int, int]
_Corners: TypeAlias = list[tuple[float, float]]
_Path: TypeAlias = str | PathLike[str]
_File: TypeAlias = _Path | bytes | bytearray
# Arrays hold 8-bit pixels: (height, width) or (height, width, channels) in RGB or RGBA order.
_Image: TypeAlias = _File | Image | NDArray[uint8] | Buffer

class QoolrError(Exception):
    """A symbol could not be created or read."""

class PayloadTooLargeError(QoolrError):
    """The payload does not fit in the requested or largest symbol."""

class NotFoundError(QoolrError):
    """No symbol was found in the image."""

class UnreadableError(QoolrError):
    """A symbol was found, but too much of it was damaged to recover the payload."""

@final
class Palette:
    """Colors used to draw a symbol."""

    def __new__(cls, name: str) -> Palette: ...
    @staticmethod
    def from_colors(colors: Sequence[_Color]) -> Palette: ...
    @staticmethod
    def from_stops(stops: Sequence[_Color], bits: int = 3) -> Palette: ...
    @staticmethod
    def from_picture(image: _Image, bits: int = 3) -> Palette: ...
    @staticmethod
    def names() -> list[str]: ...
    @property
    def bits(self) -> int: ...
    @property
    def colors(self) -> list[tuple[int, int, int]]: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __ne__(self, other: object, /) -> bool: ...

@final
class Mask:
    """A shape that symbols are cut into."""

    def __new__(
        cls, icon: str, *, rotate: float = 0.0, style: _IconStyle | None = None
    ) -> Mask: ...
    @staticmethod
    def from_picture(image: _Image) -> Mask: ...
    @staticmethod
    def icon_names() -> list[str]: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __ne__(self, other: object, /) -> bool: ...

@final
class Picture:
    """An image that the modules of a symbol form."""

    def __new__(cls, image: _Image, *, strength: float = 0.5) -> Picture: ...

@final
class Logo:
    """A picture to put on top of a symbol. The error correction fills in what it hides."""

    def __new__(
        cls, image: _Image, *, position: _LogoPosition = "center", share: float | None = None
    ) -> Logo: ...

@final
class Backdrop:
    """A picture that shines through the whole symbol without hiding any module."""

    def __new__(cls, image: _Image, *, opacity: float = 0.25) -> Backdrop: ...

@final
class QoolrConfig:
    """Settings for creating a symbol."""

    def __new__(
        cls,
        *,
        side_modules: int | None = None,
        redundancy: _Redundancy = "high",
        palette: Palette | str = "rgb8",
        mask: Mask | str | None = None,
        compression: bool = True,
    ) -> QoolrConfig: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __ne__(self, other: object, /) -> bool: ...

@final
class Style:
    """Settings for drawing."""

    def __new__(
        cls,
        *,
        shape: _ModuleShape = "square",
        module_pixels: int | None = None,
        max_pixels: int | None = None,
        margin_modules: int | None = None,
        margin_color: _Color | None = None,
        outline_color: _Color | None = None,
        outline_width: float | None = None,
        logo: Logo | None = None,
        backdrop: Backdrop | None = None,
    ) -> Style: ...

@final
class Symbol:
    """An encoded symbol, which can be drawn at any scale."""

    @property
    def side_modules(self) -> int: ...
    @property
    def parity_share(self) -> float: ...
    @property
    def palette(self) -> Palette: ...
    def to_pil(self, style: Style | None = None, *, transparent: bool = False) -> Image: ...
    def to_png(self, style: Style | None = None, *, transparent: bool = False) -> bytes: ...
    def to_svg(self, style: Style | None = None) -> str: ...
    def to_terminal(self, style: Style | None = None) -> str: ...
    def save(
        self, path: _Path, style: Style | None = None, *, transparent: bool = False
    ) -> None: ...
    def _repr_png_(self) -> bytes: ...

@final
class DecodedSymbol:
    """A symbol recovered from a photo."""

    @property
    def message(self) -> bytes: ...
    @property
    def text(self) -> str | None: ...
    @property
    def file_name(self) -> str | None: ...
    @property
    def media_type(self) -> str | None: ...
    @property
    def photo(self) -> int: ...
    @property
    def side_modules(self) -> int: ...
    @property
    def bits_per_module(self) -> int: ...
    @property
    def corners(self) -> _Corners: ...
    @property
    def is_mirrored(self) -> bool: ...
    @property
    def is_negative(self) -> bool: ...
    @property
    def misread_share(self) -> float: ...
    @property
    def rounds(self) -> int: ...
    def __eq__(self, other: object, /) -> bool: ...
    def __ne__(self, other: object, /) -> bool: ...

@final
class UnreadableSymbol:
    """A place where a symbol was located but could not be read."""

    @property
    def photo(self) -> int: ...
    @property
    def corners(self) -> _Corners: ...
    @property
    def error(self) -> QoolrError: ...

@final
class DecodedImage:
    """Everything found in one or more photos."""

    @property
    def symbols(self) -> list[DecodedSymbol]: ...
    @property
    def unreadable(self) -> list[UnreadableSymbol]: ...

def encode(
    payload: str | bytes | bytearray,
    config: QoolrConfig | None = None,
    *,
    file_name: str | None = None,
    media_type: str | None = None,
    picture: Picture | None = None,
) -> Symbol: ...
def decode(image: _Image, *, max_message_bytes: int | None = None) -> DecodedSymbol: ...
def decode_all(
    image: _Image, *, max_symbols: int | None = None, max_message_bytes: int | None = None
) -> DecodedImage: ...
def decode_burst(
    images: Sequence[_Image],
    *,
    max_symbols: int | None = None,
    max_message_bytes: int | None = None,
) -> DecodedImage: ...
def capacity_bytes(
    side_modules: int, *, bits: int = 3, redundancy: _Redundancy = "high"
) -> int: ...
def side_for_footprint(camera_pixels: float, *, pixels_per_module: float = 2.4) -> int | None: ...
