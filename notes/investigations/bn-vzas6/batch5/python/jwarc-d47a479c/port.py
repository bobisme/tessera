"""Port of jwarc `CdxRequestEncoder.encodeFormBody`."""

import io
import re
import string
import unittest
from base64 import b64encode
from typing import BinaryIO
from urllib.parse import quote, unquote_to_bytes

QUERY_STRING_LIMIT = 4096

# Everything printable except "#" stays, also "%".
UNQUOTED = string.punctuation.replace("#", "")


def encode_form_body(stream: BinaryIO) -> str:
    """The part of a CDX key that stands for a form body, starting with "&"."""
    # Read 3x the query string limit in case the body is fully percent encoded.
    body = stream.read(QUERY_STRING_LIMIT * 3)
    try:
        text = body.decode()
    except UnicodeDecodeError:
        return encode_binary_body(body)
    return "&" + quote(percent_plus_decode(text), safe=UNQUOTED)


def encode_binary_body(body: bytes) -> str:
    return "&__wb_post_data=" + b64encode(body[:QUERY_STRING_LIMIT]).decode()


def percent_plus_decode(text: str) -> str:
    """Decode "+" and percent escapes; bytes that are not UTF-8 stay escaped, in lower case."""
    return re.sub(
        r"(?:%[0-9a-fA-F]{2})+",
        lambda escapes: decode_utf8_or_escape(unquote_to_bytes(escapes[0])),
        text.replace("+", " "),
    )


def decode_utf8_or_escape(data: bytes) -> str:
    # As in the original, a malformed sequence comes out before the valid text it follows.
    out = ""
    while data:
        try:
            return out + data.decode()
        except UnicodeDecodeError as error:
            out += "".join(f"%{byte:02x}" for byte in data[error.start : error.end])
            out += data[: error.start].decode()
            data = data[error.end :]
    return out


class CdxRequestEncoderTest(unittest.TestCase):
    def assert_encoded(self, body: bytes, expected: str) -> None:
        """Encode as `CdxRequestEncoder.encode` does for a POST of a form."""
        prefix = "__wb_method=POST"
        encoded = prefix + encode_form_body(io.BytesIO(body))
        self.assertEqual(encoded[: len(prefix) + 1 + QUERY_STRING_LIMIT], expected)

    def test_percent_escape(self) -> None:
        self.assert_encoded(b"foo=bar&dir=%2Fbaz", "__wb_method=POST&foo=bar&dir=/baz")

    def test_binary(self) -> None:
        self.assert_encoded(b"\xff", "__wb_method=POST&__wb_post_data=/w==")

    def test_non_ascii(self) -> None:
        self.assert_encoded("snowman=☃".encode(), "__wb_method=POST&snowman=%E2%98%83")

    def test_incomplete_escape(self) -> None:
        self.assert_encoded(b"x=%2", "__wb_method=POST&x=%2")

    def test_large(self) -> None:
        body = "".join(f"a=%2F%2F%2F%2F%2F%2F%2F%2F{i}&" for i in range(4000))
        expected = "__wb_method=POST&" + "".join(f"a=////////{i}&" for i in range(4000))
        self.assert_encoded(body.encode(), expected[:4113])


if __name__ == "__main__":
    unittest.main()
