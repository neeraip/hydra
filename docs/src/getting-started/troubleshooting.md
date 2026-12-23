# Troubleshooting

## GUI

### macOS: "Hydra is damaged and can't be opened"

Hydra GUI macOS releases are code-signed and notarised. If Gatekeeper still shows this message, the app bundle usually has stale quarantine metadata from the download/copy step.

To open Hydra after installing it to `/Applications`, run this once in Terminal:

```sh
xattr -cr /Applications/Hydra.app
```

Then open the app normally from Finder or Spotlight.

### macOS: App opens but immediately quits

This can happen if the app was launched directly from the `.dmg` or if macOS retained stale quarantine metadata. Move `Hydra.app` to `/Applications` first, then run the `xattr -cr` command above only if the app still fails to open.

### Windows: "Windows protected your PC" (SmartScreen)

Click **More info**, then **Run anyway**. SmartScreen warns on unsigned executables. This will be resolved once Hydra's Windows builds are code-signed.

### Linux: AppImage does not open

Make the AppImage executable before running it:

```sh
chmod +x Hydra-*.AppImage
./Hydra-*.AppImage
```

If you see a FUSE-related error, install the required library:

```sh
# Ubuntu / Debian
sudo apt install libfuse2

# Fedora
sudo dnf install fuse-libs
```

### "This is a SWMM model, not a water-distribution one"

The `.inp` extension is shared by EPANET and SWMM, so a file picker cannot tell
them apart; only the parser can. Hydra detected a section the EPANET data model
has no concept of and stopped rather than misreading the file.

Nothing is wrong with the file. It belongs to the
[urban drainage engine](../engines.md): create a new urban drainage project and
import the file there, or run it with the CLI: `hydra run model.inp` routes it
to that engine automatically. See
[Foreign `.inp` dialects](../reference/inp-format.md#foreign-inp-dialects).

### Canvas features disappear after changing basemap

This should not happen in current releases, but if the map style reload fails on a specific GPU/driver stack, try:

- Switch basemap once more (for example, to **No basemap**, then back).
- Change to another project tab and return to the canvas.
- Restart Hydra to reset the map renderer.

If the issue keeps reproducing, open an issue and include your OS version, GPU model, and whether it happens on all projects or only specific large networks.

---

## CLI

### macOS: "hydra cannot be opened because the developer cannot be verified"

Pre-built macOS CLI binaries are currently not notarised. If this warning appears for a downloaded binary, clear the quarantine attribute and try again:

```sh
xattr -d com.apple.quarantine hydra
```

Then move it to your `PATH` and run normally.

### `hydra: command not found`

The `hydra` binary is not on your `PATH`.

- If you installed with `cargo install hydra-cli`, ensure `~/.cargo/bin` is on your `PATH`:
  ```sh
  export PATH="$HOME/.cargo/bin:$PATH"
  ```
  Add this line to your shell profile (`.bashrc`, `.zshrc`, etc.) to make it permanent.

- If you downloaded a pre-built binary, move it to a directory that is already on your `PATH` (e.g. `/usr/local/bin` on macOS/Linux).

### Exit code 1: Input error

Hydra refused the command, or could not read or parse the network file. Common causes:

- The file path is wrong or the file does not exist.
- The `.inp` file contains a syntax error. Check the report for the specific line.
- An output path names the model, another input, or another output. Give each file its own path.
- A URL was provided but the server returned 4xx. Verify the URL is accessible.
- `--engine` named an engine the model does not belong to, for example forcing `--engine wds` on a SWMM `.inp`. Drop the flag and let the model's own contents pick the engine. See [Foreign `.inp` dialects](../reference/inp-format.md#foreign-inp-dialects).

### Exit code 2: Solver did not converge

The hydraulic solver could not find a balanced solution for one or more time steps. This usually means the network model itself has an issue:

- Check for isolated nodes or disconnected sub-networks.
- Verify pump curves and valve settings are physically reasonable.
- Try setting `UNBALANCED CONTINUE 10` in the `[OPTIONS]` section to let the simulation proceed past the failing step and produce a partial report for diagnosis.

### Exit code 3: I/O error

Hydra could not write output. Check that the output directory exists and that you have write permission.

### Two machines report slightly different totals

The same drainage model run on two different operating systems can report
volume totals that differ slightly, typically by a few hundredths of a
percent. This is expected. Hydra is byte-for-byte reproducible on one
machine and build, at any `THREADS` width, but not across platforms: the
engine calls the system maths library for powers and arc cosines, each
platform rounds those differently in the last bit, and the
error-controlled routing step turns a last-bit difference into a
slightly different step sequence. SWMM behaves the same way, by a
smaller margin. Water distribution models are not affected, because each
hydraulic step is solved to equilibrium rather than marched.

Compare the routing continuity table in the report rather than a single
volume total. If the totals differ by less than the run's own continuity
error, both runs are equally valid. If they differ by more, open an
issue. See [Reproducibility](../reference/performance.md#reproducibility)
for the detail and the numbers.

---

## Getting Help

If the steps above do not resolve your issue, open a GitHub issue with:

- The Hydra version (`hydra -V`)
- Your operating system and version
- A minimal `.inp` file that reproduces the problem (if applicable)
- The full error message or report output

→ [Open an issue](https://github.com/neeraip/hydra/issues)
