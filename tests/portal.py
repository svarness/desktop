"""Exercise the built CLI against a private D-Bus. Never send real desktop input."""

import os
from pathlib import Path
import signal
import subprocess
import time
import unittest

from gi.repository import Gio, GLib


DEST = 'org.freedesktop.portal.Desktop'
ROOT = '/org/freedesktop/portal/desktop'
BINARY = Path(os.environ.get('CARGO_TARGET_DIR', 'target')) / 'debug/desktop'


def interface(name):
    path = Path('/usr/share/dbus-1/interfaces') / f'org.freedesktop.portal.{name}.xml'
    return Gio.DBusNodeInfo.new_for_xml(path.read_text()).interfaces[0]


class PortalTest(unittest.TestCase):
    def setUp(self):
        bus = Gio.TestDBus.new(Gio.TestDBusFlags.NONE)
        bus.up()
        self.addCleanup(bus.down)
        self.address = bus.get_bus_address()
        flags = Gio.DBusConnectionFlags
        self.conn = Gio.DBusConnection.new_for_address_sync(
            self.address, flags.AUTHENTICATION_CLIENT | flags.MESSAGE_BUS_CONNECTION)
        self.addCleanup(self.conn.close_sync)
        self.conn.call_sync('org.freedesktop.DBus', '/org/freedesktop/DBus',
                            'org.freedesktop.DBus', 'RequestName', GLib.Variant('(su)', (DEST, 0)),
                            None, Gio.DBusCallFlags.NONE, 2000)
        for name in ('ScreenCast', 'RemoteDesktop'):
            self.conn.register_object(ROOT, interface(name), self.call,
                                      lambda *_: GLib.Variant('u', 2))
        self.events = []
        self.fault = None
        self.pending = []
        self.deny = False

    def call(self, conn, sender, path, iface, method, params, reply):
        args = params.unpack()
        if method == 'Close':
            self.events.append('close')
            reply.return_value(None)
            return
        if method == 'NotifyKeyboardKeycode':
            self.session = args[0]
            code, pressed = args[-2:]
            self.events.append(code if pressed else -code)
            if self.fault and self.fault(self.events[-1]):
                # Withhold the reply *after* applying the event, simulating a stalled portal.
                self.pending.append(reply)
            else:
                reply.return_value(None)
            return
        options = args[-1]
        token = sender[1:].replace('.', '_')
        request = f"{ROOT}/request/{token}/{options['handle_token']}"
        values = {}
        if method == 'CreateSession':
            session = f"{ROOT}/session/{token}/{options['session_handle_token']}"
            conn.register_object(session, interface('Session'), self.call)
            values['session_handle'] = GLib.Variant('s', session)
        if method == 'Start':
            values['devices'] = GLib.Variant('u', 1)
        reply.return_value(GLib.Variant('(o)', (request,)))
        conn.emit_signal(sender, request, 'org.freedesktop.portal.Request', 'Response',
                         GLib.Variant('(ua{sv})', (int(self.deny and method == 'Start'), values)))

    def run_chord(self, expected=(29, 30, -30, -29, 'close')):
        env = dict(os.environ, DBUS_SESSION_BUS_ADDRESS=self.address)
        with subprocess.Popen([BINARY, 'key', 'ctrl+a'], env=env, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, text=True) as self.proc:
            deadline = time.monotonic() + 8
            try:
                while self.proc.poll() is None:
                    GLib.MainContext.default().iteration(False)
                    if time.monotonic() > deadline:
                        self.fail(f'CLI stuck after events: {self.events}')
                    time.sleep(0.001)
                self.output, self.error = self.proc.communicate()
            finally:
                if self.proc.poll() is None:
                    self.proc.kill()
        self.assertEqual(self.events, list(expected), self.error)

    def test_normal_chord(self):
        self.run_chord()
        self.assertEqual(self.proc.returncode, 0, self.error)

    def test_sigterm_after_press(self):
        def interrupt(event):
            if event == 30:
                self.proc.send_signal(signal.SIGTERM)
                return True
        self.fault = interrupt
        self.run_chord()
        self.assertNotEqual(self.proc.returncode, 0)

    def test_revocation_interrupts_pending_input(self):
        def revoke(event):
            if event == 29:
                self.conn.emit_signal(None, self.session, 'org.freedesktop.portal.Session',
                                      'Closed', GLib.Variant('(a{sv})', ({},)))
                return True
        self.fault = revoke
        self.run_chord([29, -29, 'close'])
        self.assertIn('portal session closed', self.error)

    def test_cancelled_permission_never_sends_input(self):
        self.deny = True
        self.run_chord(['close'])
        self.assertNotEqual(self.proc.returncode, 0)

    def test_interrupt_during_release(self):
        def interrupt(event):
            if event == -30 and not self.pending:
                self.proc.send_signal(signal.SIGINT)
                return True
        self.fault = interrupt
        self.run_chord([29, 30, -30, -30, -29, 'close'])
        self.assertNotEqual(self.proc.returncode, 0)

    def test_stalled_release_does_not_skip_modifier(self):
        self.fault = lambda event: event == -30 and not self.pending
        self.run_chord([29, 30, -30, -29, -30, 'close'])
        self.assertNotEqual(self.proc.returncode, 0)

    def test_stalled_press(self):
        self.fault = lambda event: event == 30
        self.run_chord()
        self.assertNotEqual(self.proc.returncode, 0)


if __name__ == '__main__':
    unittest.main()
