"""Offline checks for the bounded synthetic inputs used by Dataset Studio."""
import unittest

from encode_policy import sampled
from scenarios import scenario


class SampledTests(unittest.TestCase):
    def test_row_limits_preserve_the_seeded_scenario(self):
        for index, size in ((19, 257), (0, 257), (5, 384), (1983, 4096),
                            (1981, 4097), (1982, 4097), (99999, 4097)):
            with self.subTest(index=index):
                self.assertEqual(sampled(index), scenario(index, rows=size))


if __name__ == '__main__':
    unittest.main()
