#!/bin/bash
set -e

# 固定環境變數
export FEATURES=advertise-pqc,composite-pqc
export BOARD=waveshare-one
export VIDPID=Yubikey5
export AAGUID=a25342c03cdc44148e46f4807fca511c
export RUSTC_WRAPPER=~/.cargo/bin/sccache

# 建立輸出資料夾（可選，避免根目錄檔案過多）
OUTPUT_DIR="release"
mkdir -p "$OUTPUT_DIR"

for ff in 1 3; do
    for nt in 0 1; do

        export FORM_FACTOR=$ff
        export FIDO_NOTOUCH=$nt

        case "$FORM_FACTOR" in
            1) MBOARD="-waveshare_rp2350_one" ;;
            3) MBOARD="-waveshare_rp2350_zero" ;;
            *) unset MBOARD ;;
        esac

        case "$FIDO_NOTOUCH" in
            1) NOTOUCH="-notouch" ;;
            *) unset NOTOUCH ;;
        esac

        FILENAME="rs-key-develop${MBOARD}${NOTOUCH}.uf2"

        echo "=========================================="
        echo "開始編譯: $FILENAME"
        echo "=========================================="

        # 執行編譯與簽章
        nix develop -c bash scripts/build.sh

        picotool seal --hash --sign target/trustzone/combined.elf -t elf firmware-signed.elf -t elf \
            ~/.rs-key-secrets/secure_boot_key.pem ~/.rs-key-secrets/otp_secureboot.json \
            --major 1 --minor 0

        picotool uf2 convert firmware-signed.elf -t elf firmware-signed.uf2 --abs-block
        picotool info -a firmware-signed.uf2

        # 移動並重新命名至輸出資料夾
        mv firmware-signed.uf2 "${OUTPUT_DIR}/${FILENAME}"
    done
done

echo "全部 4 個版本編譯完成！檔案已存放在 ${OUTPUT_DIR}/ 目錄下："
ls -lh "$OUTPUT_DIR"
