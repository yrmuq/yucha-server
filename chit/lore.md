## Required Behavior

- Send attention alerts only between consenting clients in the same room and throttle both ends so a group cannot repeatedly interrupt one viewer.

## External Compatibility Constraints

- Syncplay negotiates STARTTLS on the same connection before Hello and expects the strings `true` and `false` in the reply.
- Keep the numeric Syncplay protocol version separate from the Yucha build version. Older clients compare the Hello fields to decide which commands they can send.
- Wait for the matching server counter before accepting playback reports after a forced seek or pause. Otherwise stale positions can overwrite the new room state.
- Preserve the server salt across deployments. It determines managed room identifiers and losing it breaks existing controller access.
- File sizes can be privacy hashes. Preserve strings alongside numeric sizes and relay Yucha's optional YouTube title and height.
