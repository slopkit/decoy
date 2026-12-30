# The release form of a dynamically linked program: the same compiled code, with
# only the shared libraries it loads. cram packs every store path of the closure
# of the output it is given, and the normal closure carries all of glibc (82 % of
# it locale, i18n and gconv data that a Rust program never opens), libstdc++ and
# the sanitizer runtimes next to libgcc_s, libidn2 and libunistring: 11.6 MB of
# a download, compressed.
#
#   slim = callPackage ./nix/slim-closure.nix { package = <the normal build>; };
#
# The closure of `slim` is three store paths:
#   <package.name>    the package, its executables stripped and pointed at the next
#   <glibc.name>      the loader, libc.so.6, libm.so.6 and libnss_compat.so.2 of
#                     the glibc the package was linked against
#   gcc-…-libgcc      nixpkgs' own path, unchanged: it holds only libgcc_s.so.1
# glibc and libgcc stay store paths of their own, under their own names, because
# cram writes the SBOM and THIRD_PARTY_NOTICES of an artifact from the names of
# the store paths in it, and has no other way to list a component.
#
# Nothing is compiled here and no machine code changes: the executable loses
# its symbol table and gets another loader path and RUNPATH, the loader and libc
# get another store hash in their strings. The same file is in slopkit/decoy
# and slopkit/hunt; change both.
{
  lib,
  stdenv,
  runCommand,
  patchelf,
  package,
}:
let
  glibc = stdenv.cc.libc;
  libgcc = stdenv.cc.cc.libgcc;
  loader = baseNameOf stdenv.cc.bintools.dynamicLinker;

  # DT_NEEDED of the executable and of these libraries themselves. The build
  # fails when an executable needs anything else, so a new native dependency is
  # noticed here and not on a user's machine.
  needed = [
    loader
    "libc.so.6"
    "libm.so.6"
    "libgcc_s.so.1"
  ];

  # What glibc opens by name at run time, and why it is not here:
  #   lib/gconv, lib/locale, share/locale, share/i18n   iconv_open, setlocale and
  #       gettext only. The executables import none of them (checked below).
  #   libidn2 (and libunistring)   getaddrinfo with AI_IDN only; Rust's std never
  #       sets it.
  #   libnss_files, libnss_dns   part of libc.so.6 since glibc 2.34.
  #   libnss_db, libnss_hesiod   a host's nsswitch.conf has to name them; no
  #       distribution's does.
  #   other NSS modules (systemd, resolve, myhostname, mymachines, mdns, sss)
  #       were never in the artifact: glibc skips a module it cannot load.
  # libnss_compat is kept: `passwd: compat` was the Debian and Ubuntu default
  # for years, and a program that asks for the home directory of a user without
  # $HOME would stop finding it. 15.6 KB compressed.
  plugins = [ "libnss_compat.so.2" ];

  # The files of glibc that are shipped; libgcc_s.so.1 is gcc's.
  fromGlibc = lib.remove "libgcc_s.so.1" needed ++ plugins;

  slimGlibc =
    runCommand glibc.name
      {
        # Any other store path left in a string would pull all of it back in.
        allowedReferences = [
          "out"
          libgcc
        ];
        meta = {
          description = "The parts of ${glibc.name} a slim closure loads: ${toString fromGlibc}";
          inherit (glibc.meta) homepage license;
        };
      }
      ''
        export LC_ALL=C
        mkdir -p $out/lib $out/share/doc/glibc
        cd $out/lib
        for so in ${toString fromGlibc}; do
          cp ${glibc}/lib/$so .
        done
        chmod u+w *

        # The loader and libc hold their own store path: the default library
        # directory, and where libc looks for locales and gconv modules. This
        # derivation has glibc's name, so its path is as long as glibc's and
        # can take its place byte for byte; the loader then searches this lib/.
        if [ ''${#out} != ${toString (builtins.stringLength "${glibc}")} ]; then
          echo "$out is not as long as ${glibc}" >&2
          exit 1
        fi
        sed -i "s|${glibc}|$out|g" *
        # Every other store path in them (libidn2, the libgcc glibc was built
        # with) is cut the way remove-references-to does it.
        for hash in $(cat * | grep -ao "$NIX_STORE/[a-z0-9]\{32\}" | sort -u | cut -d/ -f4); do
          [ "$NIX_STORE/$hash" = "''${out:0:''${#NIX_STORE}+33}" ] && continue
          echo "cutting the reference to $(cat * | grep -ao "$NIX_STORE/$hash-[-.+_?=a-zA-Z0-9]*" | sort -u | head -n 1)"
          sed -i "s|$NIX_STORE/$hash-|$NIX_STORE/eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee-|g" *
        done

        # libgcc_s.so.1 is loaded from here, as it was from gcc's lib/ before:
        # by the executable (RUNPATH) and by libc itself for pthread_cancel.
        ln -s ${libgcc}/lib/libgcc_s.so.1 libgcc_s.so.1

        cat > $out/share/doc/glibc/NOTICE <<EOF
        ${glibc.name}, the GNU C Library, as built by nixpkgs ${lib.version}.
        This directory holds only the shared objects a program loads:
        ${toString fromGlibc}, unchanged but for the store path in their strings.
        License: LGPL-2.1-or-later, https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html
        Source:  https://sourceware.org/git/?p=glibc.git;a=shortlog;h=refs/heads/release/${lib.versions.majorMinor glibc.version}/master
                 https://ftp.gnu.org/gnu/glibc/glibc-${lib.versions.majorMinor glibc.version}.tar.xz
                 https://github.com/NixOS/nixpkgs/tree/${lib.trivial.revisionWithDefault "master"}/pkgs/development/libraries/glibc

        lib/libgcc_s.so.1 links to ${libgcc.name}, the GCC runtime library.
        License: GPL-3.0-or-later WITH GCC-exception-3.1, https://www.gnu.org/licenses/gcc-exception-3.1.html
        Source:  https://ftp.gnu.org/gnu/gcc/gcc-${libgcc.version}/gcc-${libgcc.version}.tar.xz
        EOF
      '';

  slim =
    runCommand package.name
      {
        nativeBuildInputs = [
          patchelf
          # nm and strip
          stdenv.cc.bintools.bintools
        ];
        # The closure is this output, the slim glibc and, through it, libgcc.
        allowedReferences = [
          "out"
          slimGlibc
        ];
        passthru = {
          glibc = slimGlibc;
          # `--version` where the store holds this closure and nothing else: the
          # builder is the sandbox's own /bin/sh, so no stdenv comes along.
          tests.starts = derivation {
            name = "${package.name}-starts-alone";
            inherit (stdenv.hostPlatform) system;
            builder = "/bin/sh";
            args = [
              "-c"
              "${lib.getExe slim} --version > $out"
            ];
          };
        };
        # The outputs of `package` are not the outputs of this derivation.
        meta = removeAttrs package.meta [ "outputsToInstall" ];
      }
      ''
        export LC_ALL=C
        cp -r ${package} $out
        chmod -R u+w $out

        # The library an executable gets for a name today: the first hit on its
        # RUNPATH. It has to be the file that is shipped.
        origin() {
          local dir
          for dir in $(patchelf --print-rpath "$1" | tr : ' '); do
            [ -e "$dir/$2" ] && { realpath "$dir/$2"; return; }
          done
          echo "$2 is not on the RUNPATH of $1" >&2
          return 1
        }

        found=0
        mapfile -d "" executables < <(find $out -type f -perm -0100 -print0)
        for exe in "''${executables[@]}"; do
          # Not an ELF file, or a static one: nothing to do.
          interpreter=$(patchelf --print-interpreter "$exe" 2>/dev/null) || continue
          found=1
          if [ "$interpreter" != ${glibc}/lib/${loader} ]; then
            echo "$exe: loader $interpreter is not that of ${glibc.name}" >&2
            exit 1
          fi

          # DT_NEEDED of the executable and of every library it pulls in.
          todo=$(patchelf --print-needed "$exe" | tr '\n' ' ')
          closure=
          while [ -n "$todo" ]; do
            read -r so todo <<< "$todo"
            case " $closure " in *" $so "*) continue ;; esac
            closure="$closure $so"
            case " ${toString needed} " in
              *" $so "*) ;;
              *)
                echo "$exe: needs $so, and only ${toString needed} are shipped." >&2
                echo "Add the library to nix/slim-closure.nix, with its license." >&2
                exit 1
                ;;
            esac
            from=$(origin "$exe" "$so")
            if [ "$from" != "$(realpath ${slimGlibc}/lib/$so | sed "s|^${slimGlibc}/|${glibc}/|")" ]; then
              echo "$exe: $so comes from $from, which is not what ${slimGlibc.name} ships" >&2
              exit 1
            fi
            todo="$todo $(patchelf --print-needed "$from" | tr '\n' ' ')"
          done
          if [ "$(wc -w <<< "$closure")" != ${toString (builtins.length needed)} ]; then
            echo "$exe: loads only$closure; drop the rest of ${toString needed} from nix/slim-closure.nix" >&2
            exit 1
          fi

          # These are what makes libc open the data that is left out.
          imports=$(nm -D --undefined-only "$exe")
          if imports=$(grep -Ew 'setlocale|newlocale|iconv_open|bindtextdomain|dlopen|dlmopen' <<< "$imports"); then
            echo "$exe: imports $imports, which needs files of glibc that are not shipped" >&2
            exit 1
          fi

          # nixpkgs strips debug sections only (-S). The symbol table is of no
          # use at run time: a panic's backtrace names no functions without it,
          # and nothing reads one.
          strip --strip-all "$exe"

          # The loader path and the RUNPATH, rewritten where they are: the slim
          # glibc's path is as long as glibc's, and a shorter RUNPATH fits in
          # the old one's place. patchelf --set-interpreter would move sections
          # and add a segment; this way only .interp and .dynstr change.
          sed -i "s|${glibc}|${slimGlibc}|g" "$exe"
          patchelf --set-rpath ${slimGlibc}/lib "$exe"
          [ "$(patchelf --print-interpreter "$exe")" = ${slimGlibc}/lib/${loader} ]
        done
        [ $found = 1 ] || { echo "no dynamically linked executable in ${package.name}" >&2; exit 1; }
      '';
in
slim
