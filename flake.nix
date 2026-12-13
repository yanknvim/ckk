{
  description = "CKK - Complicated Kana to Kanji conversion program (SKK-like IME powered by Zenz)";

  inputs = {
    nixpkgs.url = "nixpkgs";
  };

  outputs = { self, nixpkgs }:
    let
      supportedSystems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = f: nixpkgs.lib.genAttrs supportedSystems (system: f system);
    in
    {
      devShells = forAllSystems (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = pkgs.mkShell {
            nativeBuildInputs = with pkgs; [
              rustc
              cargo
              rustfmt
              clippy
              cmake
              ninja
              pkg-config
              gcc
              kdePackages.extra-cmake-modules
            ];

            buildInputs = with pkgs; [
              llama-cpp
              llama-cpp.dev
              fcitx5
              nlohmann_json
              gettext
            ];

            LIBLLAMA_INCLUDE_DIR = "${pkgs.llama-cpp.dev}/include";
            LIBLLAMA_LIB_DIR = "${pkgs.llama-cpp}/lib";
            PKG_CONFIG_PATH = pkgs.lib.makeSearchPath "lib/pkgconfig" [
              pkgs.llama-cpp.dev
              pkgs.fcitx5
              pkgs.nlohmann_json
            ];
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath [
              pkgs.llama-cpp
              pkgs.fcitx5
            ];
          };
        });

      packages = forAllSystems (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          ckk = pkgs.rustPlatform.buildRustPackage {
            pname = "ckk";
            version = "0.1.0";
            src = ./.;
            cargoLock.lockFile = ./Cargo.lock;

            nativeBuildInputs = with pkgs; [
              pkg-config
            ];

            buildInputs = with pkgs; [
              llama-cpp
              llama-cpp.dev
            ];

            LIBLLAMA_INCLUDE_DIR = "${pkgs.llama-cpp.dev}/include";
            LIBLLAMA_LIB_DIR = "${pkgs.llama-cpp}/lib";

            meta = with pkgs.lib; {
              description = "SKK-like Japanese IME daemon and CLI powered by Zenz";
              license = licenses.mit;
              platforms = platforms.linux;
              mainProgram = "ckk-cli";
            };
          };

          fcitx5-ckk = pkgs.stdenv.mkDerivation {
            pname = "fcitx5-ckk";
            version = "0.1.0";
            src = ./fcitx5-ckk;

            nativeBuildInputs = with pkgs; [
              cmake
              ninja
              pkg-config
              kdePackages.extra-cmake-modules
              gettext
            ];

            buildInputs = with pkgs; [
              fcitx5
              nlohmann_json
            ];

            cmakeFlags = [
              "-DCKKD_DEFAULT_BIN=${ckk}/bin/ckkd"
            ];

            meta = with pkgs.lib; {
              description = "Fcitx5 frontend addon for CKK";
              license = licenses.mit;
              platforms = platforms.linux;
            };
          };
        in
        {
          default = ckk;
          inherit ckk fcitx5-ckk;
        });

      checks = forAllSystems (system: {
        inherit (self.packages.${system}) ckk fcitx5-ckk;
      });
    };
}
