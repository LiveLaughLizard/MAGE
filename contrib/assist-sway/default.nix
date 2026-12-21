{ pkgs ? import <nixpkgs> { } }:

assert pkgs.sway-unwrapped.version == "1.12";
pkgs.sway-unwrapped.overrideAttrs (old: {
  pname = "mage-sway-test";
  patches = (old.patches or [ ]) ++ [
    ./sway-1.12.patch
    ./confirm.patch
    ./portal.patch
  ];
  postPatch = (old.postPatch or "") + ''
    mkdir sway/assist
    cp ${./.}/{guard,live,bridge,confirm}.[ch] ${./.}/portal.c sway/assist/
  '';
})
