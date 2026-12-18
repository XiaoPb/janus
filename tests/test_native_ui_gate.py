"""Synthetic parser fixtures only; these are never native acceptance evidence."""
import unittest
from native_ui_gate import DEVICES, ROUTES, check_trace


def trace():
    out = []
    count = 0
    for compact, rail in (("true", 56), ("false", 140)):
        for route in ROUTES:
            out.append(f"JANUS_LAYOUT route={route} compact={compact} width=1024 height=720 "
                       f"rail={rail} rail_target={rail} pin_y=55 pin_h=34 slot_y=55 slot_h=34 status_h=32 "
                       f"frame_x={rail+8} frame_y=96 frame_w={1008-rail} frame_h=616 "
                       f"body_bottom=680 status_x={rail+9} status_y=680 status_w={1006-rail} "
                       "status_inner_h=31 dpi_scale=1.25 split_y=96 viewport_w=1024 viewport_h=720")
            cases = ["entry"]
            if route in DEVICES:
                cases += ["session", "recorder"]
            if route == "Plot":
                cases += ["document=1", "document=2", "document=3"]
            if route == "Settings":
                cases.extend(f"category={i}" for i in range(1, 9))
            if route == "Tools":
                cases.append("category=ota")
            for case in cases:
                out.append(f"JANUS_SMOKE_ROUTE {route} compact={compact} {case}")
                count += 1
    return "\n".join(out + [f"JANUS_SMOKE_OK {count} native Mock views (hidden)"])


class Gate(unittest.TestCase):
    def test_extensible_cases_and_real_scale_are_not_inferred_from_size(self):
        result = check_trace(trace(), "1024x720", [("Tools", "category=ota")])
        self.assertEqual(result["draws"], 58)
        self.assertTrue(result["viewportMatches"] and result["targetDpiObserved"])
        altered = trace().replace("dpi_scale=1.25", "dpi_scale=1.5").replace("viewport_w=1024", "viewport_w=1905")
        row = check_trace(altered, "1024x720")
        self.assertFalse(row["viewportMatches"])
        self.assertFalse(row["targetDpiObserved"])

    def test_same_total_cannot_hide_missing_or_duplicate_cases(self):
        for old, new in [("recorder", "unexpected"), ("document=3", "document=1"),
                         ("category=8", "category=9"), ("category=ota", "other"),
                         ("JANUS_SMOKE_OK 58", "JANUS_SMOKE_OK 0")]:
            with self.subTest(old=old), self.assertRaises(ValueError):
                check_trace(trace().replace(old, new, 1), "1024x720")

    def test_invalid_geometry_and_missing_probes_fail(self):
        for old, new in [("rail=56", "rail=220"), ("rail_target=140", "rail_target=220"), ("status_x=149", "status_x=0"),
                         ("frame_x=64", "frame_x=56"), ("frame_h=616", "frame_h=624"),
                         ("frame_w=868", "frame_w=804"), ("status_x=65", "status_x=56"),
                         ("status_y=680", "status_y=688"), ("status_inner_h=31", "status_inner_h=32"),
                         ("body_bottom=680", "body_bottom=684"), ("status_w=950", "status_w=968"),
                         ("slot_h=34", "slot_h=35"), ("split_y=96", "split_y=NaN"),
                         ("dpi_scale=1.25", "dpi_scale=0"), ("JANUS_LAYOUT", "UNOBSERVED")]:
            with self.subTest(old=old), self.assertRaises(ValueError):
                check_trace(trace().replace(old, new, 1), "1024x720")

    def test_requested_variants_must_be_confirmed_by_the_application(self):
        header = "JANUS_SMOKE_VARIANT zh-CN Dark\n"
        row = check_trace(header + trace(), "1024x720", variant="zh-dark")
        self.assertEqual(row["variant"], "zh-CN Dark")
        for prefix in ["", header * 2, "JANUS_SMOKE_VARIANT en Light\n"]:
            with self.assertRaises(ValueError):
                check_trace(prefix + trace(), "1024x720", variant="zh-dark")

    def test_empty_or_incomplete_runs_fail(self):
        for log in ["", "JANUS_SMOKE_OK 0 native Mock views (hidden)", trace().split("JANUS_SMOKE_OK")[0]]:
            with self.assertRaises(ValueError):
                check_trace(log, "1024x720")
        with self.assertRaises(ValueError):
            check_trace(trace(), "1024x720", [("Tools", "not-rendered")])


if __name__ == "__main__":
    unittest.main()
