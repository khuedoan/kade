"""Check the foreground job with an output stream that can return short writes."""

import io
import unittest

import soak


class ShortWriter(io.BytesIO):
    def __init__(self, limit):
        super().__init__()
        self.limit = limit

    def write(self, data):
        return super().write(data[: self.limit])


class BurstTest(unittest.TestCase):
    def test_interrupted_writes_keep_every_byte(self):
        output = ShortWriter(1009)
        soak.write_burst(output)
        self.assertEqual(output.getvalue(), (b"." * 62 + b"\n") * 65_536)

    def test_no_progress_fails(self):
        with self.assertRaises(OSError):
            soak.write_burst(ShortWriter(0))


if __name__ == "__main__":
    unittest.main()
