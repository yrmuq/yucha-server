"""Optional interoperability test using Syncplay's real Twisted protocol on PYTHONPATH."""
from contextlib import ExitStack
import hashlib
import socket
import time
from unittest.mock import Mock

import syncplay
from syncplay.protocols import SyncClientProtocol
from syncplay.utils import RoomPasswordProvider

from protocol import PASSWORD, SALT, server


class Session:
    def __init__(self, resources, port, user):
        self.socket = resources.enter_context(socket.create_connection(("127.0.0.1", port), timeout=5))
        self.rx = resources.enter_context(self.socket.makefile("rb"))
        self.app = Mock()
        self.app.getUsername.return_value = user
        self.app.getRoom.return_value = "Screening"
        self.app.getPassword.return_value = hashlib.md5(PASSWORD.encode()).hexdigest()
        self.app.getFeatures.return_value = {"chat": True, "persistentRooms": True,
                                              "setOthersReadiness": True, "uiMode": "GUI"}
        self.app.getLocalState.return_value = (None, None, False, False)
        self.app._clientSupportsTLS = False
        self.protocol = SyncClientProtocol(self.app)
        io = Mock()
        io.write.side_effect = self.socket.sendall
        io.disconnecting = False
        self.protocol.makeConnection(io)
        self.wait(self.app.updateGlobalState)
        self.app.connected.assert_called_once()
        self.app.setUsername.assert_called_once_with(user)

    def wait(self, callback, condition=lambda args: True):
        start = time.monotonic()
        while time.monotonic() - start < 8:
            line = self.rx.readline(16387)
            assert line.endswith(b"\r\n"), line[:100]
            self.protocol.dataReceived(line)
            if callback.called and condition(callback.call_args.args):
                return callback.call_args.args
        raise AssertionError(callback)


with ExitStack() as context:
    port = context.enter_context(server())
    a = Session(context, port, "Lime")
    b = Session(context, port, "Mint")
    a.protocol.sendChatMessage("Привет")
    b.wait(b.app.ui.showChatMessage, lambda args: args == ("Lime", "Привет"))
    a.protocol.setPlaylist(["one.mp4", "two.mp4"])
    a.protocol.setPlaylistIndex(1)
    b.wait(b.app.playlist.changeToPlaylistIndex, lambda args: args[0] == 1)
    a.protocol.sendState(42.25, True, True, 0, stateChange=True)
    b.wait(b.app.updateGlobalState, lambda args: args[:4] == (42.25, True, True, "Lime"))
    a.protocol.requestControlledRoom("cinema", "AB-111-222")
    created = a.wait(a.app.controlledRoomCreated)
    assert RoomPasswordProvider.check(created[0], created[1], SALT)
    print(f"Syncplay {syncplay.version} protocol passed")
