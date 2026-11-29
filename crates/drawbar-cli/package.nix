# `drawbar-cli` for this host. It also runs the binary it installed, as an install check.
{ mkCrate, cliInstallCheck }:
(mkCrate {
  crate = "drawbar-cli";
  meta.mainProgram = "drawbar-cli";
}).overrideAttrs
  (cliInstallCheck {
    bin = "bin/drawbar-cli";
  })
