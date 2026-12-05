"""Tools steps: a failing step stops the ones after it (PR #45 by BottyIvan). QT_QPA_PLATFORM=offscreen python3 test_valhalla.py"""
import os, runpy, sys, unittest
from pathlib import Path
from unittest.mock import patch
os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
from PySide6.QtCore import QEventLoop, QTimer
from PySide6.QtWidgets import QApplication, QMessageBox
LAUNCHER = str(Path(__file__).with_name("valhalla.py"))

class ToolStepsTest(unittest.TestCase):
    def test_failures_stop_steps(self):
        launcher = runpy.run_path(LAUNCHER)
        g = launcher["run_window"].__globals__
        def exercise(app):
            w = next(w for w in app.topLevelWidgets() if hasattr(w, "run_steps"))
            def run(steps, play=False):
                w.console_out.clear(); w.play_after_prepare = play
                w.run_steps(steps, dict(os.environ))
                loop = QEventLoop(); t = QTimer()
                t.timeout.connect(lambda: loop.quit() if w.tool is None else None); t.start(10)
                QTimer.singleShot(3000, loop.quit); loop.exec(); t.stop()
                self.assertIsNone(w.tool, "tool did not finish")
                return w.console_out.toPlainText()
            text = run([["bash", "-c", "exit 7"], ["bash", "-c", "echo SECOND_WAS_STARTED"]], True)
            self.assertIn("Failed: bash ended with code 7", text); self.assertNotIn("SECOND_WAS_STARTED", text)
            self.assertNotIn("Done.", text); self.assertFalse(w.play_after_prepare)
            self.assertTrue(w.prepare_button.isEnabled()); self.assertTrue(w.setup_button.isEnabled())
            text = run([["/nonexistent/valhalla-test-command"]])
            self.assertIn("Failed: could not start", text); self.assertNotIn("Done.", text)
            text = run([["bash", "-c", "kill -s TERM $$"], ["bash", "-c", "echo SECOND_WAS_STARTED"]])
            self.assertIn("Failed: bash crashed", text); self.assertNotIn("SECOND_WAS_STARTED", text)
            text = run([["bash", "-c", "echo FIRST"], ["bash", "-c", "echo SUCCESS"]])
            self.assertIn("SUCCESS", text); self.assertIn("Done.", text)
            return 0
        with patch.dict(g, {"log": lambda *_: None}), \
             patch.object(launcher["Settings"], "save", lambda self: None), \
             patch.object(QMessageBox, "warning", lambda *a, **k: None), \
             patch.object(QMessageBox, "information", lambda *a, **k: None), \
             patch.object(QApplication, "exec", exercise):
            self.assertEqual(launcher["run_window"](), 0)
unittest.main()
