"""Profile pictures: any photo in, one small clean JPEG out.

The uploaded file itself is never stored or served. It is decoded and drawn again, so whatever else was in it (the
place a photo was taken, a camera's serial number, bytes meant for some other program) is gone.
"""
import hashlib
import io
import threading

SIZE = 512
MAX_BYTES = 10 * 1024 * 1024
MAX_PIXELS = 50_000_000  # a 48-megapixel phone photo fits; a file built to unpack into gigabytes doesn't
MAX_PIXELS_WHOLE = 25_000_000  # for PNG and WebP: they can't be unpacked smaller, and take 13 bytes a pixel on the way
FORMATS = ("JPEG", "PNG", "WEBP")
BACKGROUND = (0x19, 0x1C, 0x20)  # the web app's --panel, behind a see-through picture

_one_at_a_time = threading.Lock()  # a large picture takes a lot of memory while it is open


class Refused(ValueError):
    status = 400


class TooBig(Refused):
    status = 413


class NotAPicture(Refused):
    status = 415


def clean(raw: bytes) -> bytes:
    """The middle square of a picture, upright, as a fresh SIZE x SIZE JPEG. Raises Refused with what is wrong."""
    from PIL import Image, ImageOps, UnidentifiedImageError
    if not raw:
        raise Refused("Choose a picture first")
    if len(raw) > MAX_BYTES:
        raise TooBig(f"That picture is larger than {MAX_BYTES // 1024 ** 2} MB")
    with _one_at_a_time:
        try:
            im = Image.open(io.BytesIO(raw), formats=FORMATS)
            jpeg = im.format in ("JPEG", "MPO")  # Pillow's name for a JPEG with a second picture inside, a camera's preview
            if im.width * im.height > (MAX_PIXELS if jpeg else min(MAX_PIXELS, MAX_PIXELS_WHOLE)):  # known from the header, before anything is unpacked
                raise Refused("That picture has too many pixels, it is too large to use")
            im.draft("RGB", (SIZE * 2, SIZE * 2))  # a JPEG can be unpacked at a smaller size straight away
            im = ImageOps.exif_transpose(im)
            im = ImageOps.fit(im.convert("RGBA"), (SIZE, SIZE), Image.Resampling.LANCZOS)
            flat = Image.new("RGB", im.size, BACKGROUND)
            flat.paste(im, mask=im.getchannel("A"))
        except Image.DecompressionBombError as e:
            raise Refused("That picture has too many pixels, it is too large to use") from e
        except UnidentifiedImageError as e:
            raise NotAPicture("Use a JPEG, PNG or WebP picture") from e
        except Refused:
            raise
        except Exception as e:  # a broken file can fail anywhere inside the decoder, with nearly any error
            raise Refused("That picture is damaged and can't be read") from e
    out = io.BytesIO()
    flat.save(out, "JPEG", quality=88, optimize=True)
    return out.getvalue()


def version(jpeg: bytes) -> str:
    return hashlib.sha256(jpeg).hexdigest()[:12]


def url(account: str, ver: str | None) -> str | None:
    """Where a person's picture is, or None. The version changes with the picture, so a client can keep it for good."""
    return f"/api/avatars/{account}?v={ver}" if ver else None
