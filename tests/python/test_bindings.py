"""Tests of the Python package."""

import subprocess
import sys
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
import pytest
from icon_to_image import IconRenderer
from PIL import Image

import qoolr


@pytest.fixture(scope="module")
def symbol() -> qoolr.Symbol:
    return qoolr.encode("hello")


@pytest.fixture(scope="module")
def sun() -> Image.Image:
    y, x = np.mgrid[:200, :200]
    is_sun = np.hypot(x - 100, y - 100) < 60
    pixels = np.where(is_sun[..., None], [255, 200, 60], [40, 70, 160])
    return Image.fromarray(pixels.astype(np.uint8))


@pytest.mark.parametrize("payload", ["héllo 🎨", b"\x00\xff\x80", bytearray(b"abc"), b""])
def test_payloads_come_back(payload: str | bytes | bytearray) -> None:
    decoded = qoolr.decode(qoolr.encode(payload).to_png())
    expected = payload.encode() if isinstance(payload, str) else bytes(payload)
    assert decoded.message == expected


def test_files_keep_their_name_and_type() -> None:
    symbol = qoolr.encode(b"%PDF", file_name="größe.pdf", media_type="application/pdf")
    decoded = qoolr.decode(symbol.to_png())
    assert decoded.message == b"%PDF"
    assert (decoded.file_name, decoded.media_type) == ("größe.pdf", "application/pdf")
    plain = qoolr.decode(qoolr.encode("a").to_png())
    assert (plain.file_name, plain.media_type) == (None, None)
    with pytest.raises(qoolr.QoolrError, match="no slashes"):
        qoolr.encode("a", file_name="../a")
    with pytest.raises(qoolr.QoolrError, match="text/plain"):
        qoolr.encode("a", media_type="pdf")


def test_photo_files_are_turned_upright(tmp_path: Path) -> None:
    photo = Image.new("RGB", (900, 600), "white")
    photo.paste(qoolr.encode("hi").to_pil(qoolr.Style(max_pixels=200)), (50, 50))
    exif = Image.Exif()
    exif[0x0112] = 6  # Shown after a quarter turn clockwise.
    path = tmp_path / "phone.jpg"
    photo.save(path, exif=exif, quality=95)
    corners = qoolr.decode(path).corners
    # The top edge became the right one.
    assert max(x for x, _ in corners) == pytest.approx(600 - 58, abs=3)
    assert min(y for _, y in corners) == pytest.approx(58, abs=3)
    in_memory = qoolr.decode(Image.open(path)).corners
    assert min(in_memory, key=sum) == pytest.approx((58, 58), abs=3)


def run_command(directory: Path, *arguments: str) -> subprocess.CompletedProcess[bytes]:
    program = Path(sys.executable).with_name("qoolr")
    return subprocess.run([program, *arguments], check=False, cwd=directory, capture_output=True)


def test_command_line(tmp_path: Path) -> None:
    (tmp_path / "notes.txt").write_text("from a file")
    encoded = run_command(tmp_path, "encode", "notes.txt", "-o", "code.png", "--mask", "heart")
    assert encoded.returncode == 0, encoded.stderr
    assert qoolr.decode(tmp_path / "code.png").file_name == "notes.txt"
    assert run_command(tmp_path, "decode", "code.png").stdout == b"from a file"
    Image.new("RGB", (100, 100)).save(tmp_path / "blank.png")
    assert run_command(tmp_path, "decode", "blank.png").returncode == 3
    assert run_command(tmp_path, "decode").returncode == 2
    assert b"Usage: qoolr" in run_command(tmp_path, "--help").stdout
    assert "_main" not in dir(qoolr)


def test_binary_messages_have_no_text() -> None:
    assert qoolr.decode(qoolr.encode(b"\xff\xfe").to_png()).text is None


@pytest.mark.parametrize(
    "convert",
    [
        lambda image: image,
        lambda image: image.convert("L"),
        lambda image: image.convert("RGBA"),
        lambda image: image.convert("P"),
        lambda image: image.convert("CMYK"),
        np.asarray,
        lambda image: np.asarray(image)[..., ::-1],
        lambda image: np.asarray(image.convert("L")),
        lambda image: np.asarray(image.convert("RGBA")),
        lambda image: np.ascontiguousarray(image).data,
    ],
    ids=["RGB", "L", "RGBA", "P", "CMYK", "array", "BGR view", "gray array", "RGBA array", "view"],
)
def test_images_in_memory(convert: Callable[[Image.Image], Image.Image]) -> None:
    image = qoolr.encode("hello", qoolr.QoolrConfig(palette="viridis4")).to_pil()
    assert qoolr.decode(convert(image)).text == "hello"


@pytest.mark.parametrize("extension", ["png", "webp", "PNG"])
def test_files(tmp_path: Path, symbol: qoolr.Symbol, extension: str) -> None:
    path = tmp_path / f"symbol.{extension}"
    symbol.save(path)
    assert qoolr.decode(path).text == "hello"
    assert qoolr.decode(str(path)).text == "hello"
    assert qoolr.decode(path.read_bytes()).text == "hello"


def test_svg_and_terminal(tmp_path: Path, symbol: qoolr.Symbol) -> None:
    symbol.save(tmp_path / "symbol.svg")
    assert (tmp_path / "symbol.svg").read_text() == symbol.to_svg()
    assert symbol.to_svg().startswith("<svg")
    assert "\x1b[" in symbol.to_terminal()


def test_unsuitable_files_are_refused(tmp_path: Path, symbol: qoolr.Symbol) -> None:
    with pytest.raises(ValueError, match="use .png, .webp or .svg"):
        symbol.save(tmp_path / "symbol.jpg")
    with pytest.raises(ValueError, match="transparent"):
        symbol.save(tmp_path / "symbol.svg", transparent=True)
    with pytest.raises(FileNotFoundError, match="missing.png"):
        qoolr.decode(tmp_path / "missing.png")
    with pytest.raises(ValueError):
        qoolr.decode(b"not an image")


@pytest.mark.parametrize("image", [np.zeros((9, 9)), np.zeros((9, 9, 2), np.uint8), 5, None])
def test_unsuitable_pixels_are_refused(image: object) -> None:
    with pytest.raises((TypeError, ValueError), match="expected"):
        qoolr.decode(image)  # type: ignore[arg-type]


@pytest.mark.parametrize("shape", [(0, 0), (0, 9, 3), (1, 1), (9, 9, 4)])
def test_tiny_pictures_show_nothing(shape: tuple[int, ...]) -> None:
    with pytest.raises(qoolr.NotFoundError):
        qoolr.decode(np.zeros(shape, np.uint8))


def test_configuration(symbol: qoolr.Symbol) -> None:
    config = qoolr.QoolrConfig(side_modules=112, redundancy="extreme", palette="viridis4")
    assert config == qoolr.QoolrConfig(
        side_modules=112, redundancy="extreme", palette=qoolr.Palette("viridis4")
    )
    assert config != qoolr.QoolrConfig()
    configured = qoolr.encode("hello", config)
    assert configured.side_modules == 112
    assert configured.palette.bits == 2
    assert symbol.side_modules == 22


def test_wrong_settings_are_named() -> None:
    with pytest.raises(ValueError, match="low, medium, high, extreme"):
        qoolr.QoolrConfig(redundancy="max")  # type: ignore[arg-type]
    with pytest.raises(qoolr.QoolrError, match="palette"):
        qoolr.QoolrConfig(palette="no such palette")
    with pytest.raises(ValueError, match="#14183c"):
        qoolr.Style(margin_color="reddish")
    with pytest.raises(ValueError, match="exclude"):
        qoolr.Style(module_pixels=3, max_pixels=300)


def test_palettes(sun: Image.Image) -> None:
    colors: list[str | tuple[int, int, int]] = [(20, 24, 60), "#c8285a", "#ff8c5a", "#fff0dc"]
    palette = qoolr.Palette.from_colors(colors)
    assert palette == qoolr.Palette("#14183c,#c8285a,#ff8c5a,#fff0dc")
    assert len(palette.colors) == 4
    assert eval(repr(palette), {"Palette": qoolr.Palette}) == palette
    assert qoolr.Palette.from_stops(["#000000", "#ffffff"], bits=1).bits == 1
    assert qoolr.Palette.from_picture(sun, bits=1).bits == 1
    assert "viridis" in qoolr.Palette.names()


def test_capacity() -> None:
    assert qoolr.capacity_bytes(112) == 2137
    assert qoolr.capacity_bytes(112, redundancy="low") == 3832
    assert qoolr.capacity_bytes(23) == 0
    assert qoolr.side_for_footprint(270) == 112
    assert qoolr.side_for_footprint(10) is None
    with pytest.raises(qoolr.PayloadTooLargeError):
        qoolr.encode(np.random.default_rng(7).bytes(6000), qoolr.QoolrConfig(side_modules=58))


@pytest.mark.parametrize("shape", ["square", "fluid", "dots", "tiles", "diamonds"])
def test_styles(sun: Image.Image, shape: str) -> None:
    symbol = qoolr.encode("hello", qoolr.QoolrConfig(side_modules=112))
    style = qoolr.Style(
        shape=shape,  # type: ignore[arg-type]
        max_pixels=700,
        margin_modules=2,
        margin_color=(250, 250, 250),
        logo=qoolr.Logo(sun, position="bottom-right", share=0.03),
        backdrop=qoolr.Backdrop(sun, opacity=0.1),
    )
    image = symbol.to_pil(style)
    assert 580 <= image.width <= 700
    assert image.getpixel((0, 0)) != (0, 0, 0)
    assert qoolr.decode(image).text == "hello"


def test_transparent_backgrounds() -> None:
    image = qoolr.encode("hello", qoolr.QoolrConfig(mask="heart")).to_pil(transparent=True)
    assert image.mode == "RGBA"
    assert image.getpixel((0, 0))[3] == 0  # type: ignore[index]
    assert qoolr.decode(image).text == "hello"


def test_pictures(sun: Image.Image) -> None:
    symbol = qoolr.encode("hello", picture=qoolr.Picture(sun, strength=0.4))
    assert qoolr.decode(symbol.to_pil()).text == "hello"


def test_icon_masks() -> None:
    config = qoolr.QoolrConfig(mask=qoolr.Mask("cat", rotate=20))
    assert config != qoolr.QoolrConfig(mask="cat")
    assert qoolr.decode(qoolr.encode("meow", config).to_pil()).text == "meow"
    assert qoolr.Mask("star", style="regular") != qoolr.Mask("star", style="solid")
    assert qoolr.Mask("fa-heart") == qoolr.Mask("heart")
    names = qoolr.Mask.icon_names()
    assert names == sorted(names)
    assert "heart" in names
    with pytest.raises(ValueError, match="no such icon"):
        qoolr.QoolrConfig(mask="no such icon")


def test_unreadable_masks_are_not_saved(tmp_path: Path) -> None:
    symbol = qoolr.encode("thin", qoolr.QoolrConfig(mask="opencart"))
    small = qoolr.Style(module_pixels=1)
    with pytest.raises(qoolr.QoolrError, match="more pixels per module"):
        symbol.save(tmp_path / "thin.png", small)
    assert not (tmp_path / "thin.png").exists()
    for transparent in (False, True):
        with pytest.raises(qoolr.QoolrError, match="unreadable"):
            symbol.to_pil(small, transparent=transparent)


def test_wide_icons_are_not_clipped_when_rotated() -> None:
    canvas = IconRenderer().render_icon(
        "opencart", 1024, 1024, 280, background_color=None, rotate=60
    )
    assert qoolr.Mask("opencart", rotate=60) == qoolr.Mask.from_picture(
        canvas.crop((256, 256, 768, 768))
    )
    left, top, right, bottom = canvas.getchannel("A").getbbox() or (0, 0, 0, 0)
    assert min(left, top) >= 256 and max(right, bottom) <= 768


def test_masks_from_rendered_icons() -> None:
    icon = IconRenderer().render_icon("cloud", background_color=None)
    symbol = qoolr.encode("rain", qoolr.QoolrConfig(mask=qoolr.Mask.from_picture(icon)))
    assert qoolr.decode(symbol.to_pil()).text == "rain"
    with pytest.raises(qoolr.QoolrError, match="empty"):
        qoolr.Mask.from_picture(Image.new("RGBA", (50, 50)))


def test_message_limit() -> None:
    image = qoolr.encode(b"a" * 5000).to_png()
    assert len(qoolr.decode(image, max_message_bytes=5000).message) == 5000
    with pytest.raises(qoolr.QoolrError, match="limit of 4999"):
        qoolr.decode(image, max_message_bytes=4999)
    found = qoolr.decode_all(image, max_message_bytes=4999)
    assert not found.symbols
    assert isinstance(found.unreadable[0].error, qoolr.QoolrError)


def test_several_symbols_in_one_photo() -> None:
    photo = Image.new("RGB", (900, 450), "gray")
    for index, text in enumerate(["left", "right"]):
        photo.paste(qoolr.encode(text).to_pil(qoolr.Style(max_pixels=350)), (40 + 450 * index, 40))
    found = qoolr.decode_all(photo)
    assert [symbol.text for symbol in found.symbols] == ["left", "right"]
    assert found.symbols[0].corners[0] == pytest.approx((54, 54), abs=4)
    assert len(qoolr.decode_all(photo, max_symbols=1).symbols) == 1


def test_bursts(symbol: qoolr.Symbol) -> None:
    blank = Image.new("RGB", (100, 100))
    found = qoolr.decode_burst([blank, symbol.to_pil()])
    assert [(symbol.text, symbol.photo) for symbol in found.symbols] == [("hello", 1)]


def test_threads_share_objects(symbol: qoolr.Symbol) -> None:
    with ThreadPoolExecutor(4) as pool:
        texts = pool.map(lambda _: qoolr.decode(symbol.to_pil()).text, range(16))
        assert list(texts) == ["hello"] * 16
