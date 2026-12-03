# Federation

The hosts file lists one host name per line: `~/.config/switchboard/hosts`, or
the path in `SWITCHBOARD_HOSTS`. For each host the hub runs
`ssh HOST ~/.local/bin/switchboard stream` with a key made for that host only.

Set up each host NAME by hand. The key can run only `switchboard stream` on the
host, so the hub never holds a shell login there.

1. On the hub, make the key:

   ```
   ssh-keygen -t ed25519 -f ~/.ssh/switchboard_NAME -N ''
   ```

2. Allow the key on the host, restricted to the stream. This appends one line to
   the host's `~/.ssh/authorized_keys` over your normal login:

   ```
   echo "restrict,command=\"~/.local/bin/switchboard stream\" $(cat ~/.ssh/switchboard_NAME.pub)" | ssh NAME 'cat >> ~/.ssh/authorized_keys'
   ```

   The line reads `restrict,command="~/.local/bin/switchboard stream" ssh-ed25519 AAAA...`.
   To limit the key to the hub's address, add `,from="HUB_ADDRESS"` after the
   command, with the real address in place of `HUB_ADDRESS`.

The host must already be in `~/.ssh/known_hosts`; ssh runs in BatchMode and
will not ask. Without the key file the host stays down, and a key added later
is picked up without a restart.

Check that the key gets the stream and not a shell:
`ssh -o IdentitiesOnly=yes -i ~/.ssh/switchboard_NAME NAME id` prints stream
lines, not `id` output.

The hub refuses a stream that was not started by the forced command, and the
host stays down. A fallback `IdentityFile` in `~/.ssh/config` would otherwise
log in with a different key and get a full shell without any sign of it.

`switchboard attach` keeps using your normal ssh key.
