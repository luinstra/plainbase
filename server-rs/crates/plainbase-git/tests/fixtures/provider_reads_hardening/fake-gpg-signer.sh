#!/bin/sh
# Signs nothing: git runs `gpg.program --status-fd=2 -bsau <key>` to sign a commit, reads the status lines from stderr
# and stores stdout as the signature. Printing a creation status and a placeholder block gives a commit with a `gpgsig`
# header, which is all a signature-verifying read needs to run the verify program. The payload git pipes in is read to
# the end first, so git never writes into a closed pipe.
while read -r _; do :; done
printf '\n[GNUPG:] SIG_CREATED D 1 8 00 0 X\n' >&2
printf '%s\n' '-----BEGIN PGP SIGNATURE-----' '' 'placeholder' '-----END PGP SIGNATURE-----'
exit 0
