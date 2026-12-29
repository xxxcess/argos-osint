import io
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

import fleetworks_doc_links as docs


class DocumentationReferences(unittest.TestCase):
    def test_mixed_links_fences_and_duplicate_headings(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            page = root / "résumé notes.md"
            page.write_text(
                "# Intro\n# Intro\n[again](#intro-1)\n"
                "~~~\n[ignored](missing.md)\n~~~\n"
                '```html\n<img src="missing.png">\n```\n'
                '<img src="asset.png">\n<a href="page.html#details">details</a>\n',
                encoding="utf-8",
            )
            (root / "page.html").write_text("<a name='details'></a>", encoding="utf-8")
            (root / "asset.png").write_bytes(b"\xff")
            (root / "plain.md").write_text("[bad](page.html#absent)", encoding="utf-8")
            listing = b"".join(bytes(p.name, "utf-8") + b"\0" for p in root.iterdir())
            output = io.StringIO()
            with patch.object(docs, "ROOT", root), patch.object(
                docs.subprocess, "check_output", return_value=listing
            ), redirect_stdout(output):
                self.assertEqual(docs.main(), 1)
            self.assertEqual(output.getvalue().splitlines(), [
                "plain.md: missing anchor page.html#absent",
                "Checked 4 relative documentation references, 1 broken",
            ])
