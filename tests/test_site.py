"""Contracts for the scroll walkthrough in docs/site and its README preview."""
import re
import unittest
from html.parser import HTMLParser
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SITE = ROOT / "docs" / "site"


class Page(HTMLParser):
    def __init__(self):
        super().__init__()
        self.refs, self.steps, self.frame_shots, self.titles = [], [], [], []
        self.csp = None
        self._in_step_h2 = False

    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        for key in ("src", "href"):
            if a.get(key):
                self.refs.append((tag, a[key]))
        if tag == "meta" and a.get("http-equiv") == "Content-Security-Policy":
            self.csp = a.get("content")
        if tag == "article" and "step" in a.get("class", "").split():
            self.steps.append(a["data-shot"])
        if tag == "img" and a.get("data-shot"):
            self.frame_shots.append(a["data-shot"])
        if tag == "h2" and self.steps and len(self.titles) < len(self.steps):
            self._in_step_h2 = True

    def handle_endtag(self, tag):
        if tag == "h2":
            self._in_step_h2 = False

    def handle_data(self, data):
        if self._in_step_h2:
            self.titles.append(data.strip())


class SiteTests(unittest.TestCase):
    def setUp(self):
        self.page = Page()
        self.page.feed((SITE / "index.html").read_text(encoding="utf-8"))

    def test_every_local_reference_exists(self):
        for tag, ref in self.page.refs:
            if tag == "a" and ref.startswith("https://"):
                continue
            self.assertFalse(re.match(r"^[a-z]+:", ref), f"{tag} loads {ref} from outside the site")
            self.assertTrue((SITE / ref).is_file(), f"{ref} is referenced but missing")

    def test_page_loads_nothing_from_other_origins(self):
        self.assertIn("default-src 'self'", self.page.csp)
        for name in ("site.css", "site.js"):
            source = (SITE / name).read_text(encoding="utf-8")
            self.assertNotRegex(source, r"https?://", f"{name} reaches the network")
            self.assertNotIn("url(", source, f"{name} loads assets the CSP does not list")

    def test_each_step_has_exactly_one_screen_shot(self):
        self.assertGreaterEqual(len(self.page.steps), 6)
        self.assertEqual(sorted(self.page.steps), sorted(self.page.frame_shots))
        self.assertEqual(len(set(self.page.steps)), len(self.page.steps))

    def test_published_files_stay_small(self):
        shots = sum(p.stat().st_size for p in (SITE / "shots").iterdir())
        self.assertLess(shots, 3_000_000)
        for name, budget in (("preview.gif", 8_000_000), ("preview.mp4", 4_000_000)):
            self.assertLess((SITE / name).stat().st_size, budget, name)

    def test_readme_shows_the_preview_and_the_same_steps(self):
        readme = (ROOT / "README.md").read_text(encoding="utf-8")
        self.assertIn("docs/site/preview.gif", readme)
        self.assertIn("docs/site/preview.mp4", readme)
        positions = [readme.find(f"**{title}**") for title in self.page.titles]
        self.assertNotIn(-1, positions, f"README misses a step of {self.page.titles}")
        self.assertEqual(positions, sorted(positions), "README lists the steps out of order")

    def test_pages_workflow_publishes_only_the_site(self):
        workflow = (ROOT / ".github" / "workflows" / "pages.yml").read_text(encoding="utf-8")
        self.assertIn("runs-on: ubuntu-latest", workflow)
        self.assertIn("actions/deploy-pages@", workflow)
        for name in ("index.html", "site.css", "site.js", "shots"):
            self.assertIn(f"docs/site/{name}", workflow)
        self.assertNotIn("cp -r docs/site _site", workflow)


if __name__ == "__main__":
    unittest.main()
