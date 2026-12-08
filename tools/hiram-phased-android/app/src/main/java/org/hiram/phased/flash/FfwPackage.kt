package org.hiram.phased.flash

import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.StandardCharsets
import java.security.MessageDigest
import java.util.Locale
import java.util.zip.CRC32
import java.util.zip.ZipEntry
import java.util.zip.ZipInputStream

/**
 * Validated `.ffw` firmware update package (format `ferrite-update-1`, matching `tools/ffw.py`
 * and `tools/btf.py` byte-for-byte), including strict UPD-24 SPI safety enforcement so
 * calibration (`0x00F000`), the stock update area (`0x300000`), layout header, migration mark,
 * or MCU option bytes can never be written regardless of manifest contents.
 */
data class SpiPart(
    val name: String,
    val addr: Int,
    val maxBytes: Int,
    val data: ByteArray,
) {
    val crc32: Long
        get() = CRC32().apply { update(data) }.value
}

data class FfwPackage(
    val sourceLabel: String,
    val version: String,
    val build: String,
    val kind: String,
    val model: String,
    val layout: Int,
    val signed: Boolean,
    val firmwareBtf: ByteArray,
    val unpackedImage: ByteArray,
    val spiParts: List<SpiPart>,
) {
    val mcuBlocks: Int
        get() = (firmwareBtf.size + BLOCK - 1) / BLOCK

    val summaryLine: String
        get() {
            val sigTag = if (signed) "signed" else "dev-unsigned"
            val partsStr = if (spiParts.isEmpty()) "no SPI parts" else "${spiParts.size} SPI parts"
            return "Hiram/Ferrite $version build $build ($kind, layout $layout, $sigTag) · $mcuBlocks blks · $partsStr"
        }

    companion object {
        const val FORMAT = "ferrite-update-1"
        const val MODEL = "RT-950"
        const val LAYOUT = 3
        const val SECTOR = 0x1000
        const val BLOCK = 0x400
        const val KEY_OFF = 0x400
        const val ENC_START = 0x800
        const val APP_BASE = 0x08003000L
        const val BOOT_MAX = 0xFD000
        const val BTF_MAX = BOOT_MAX + BLOCK
        const val MODEL_OFF = 0x3E0
        const val MODEL_OFF_BOOT = 0x7E0
        val MODEL_TAG: ByteArray = "RT-950      ".toByteArray(StandardCharsets.US_ASCII)
        const val PART_HEADER = 32
        const val PART_FORMAT = 1

        // UPD-24: never written, whatever a manifest says
        val FORBIDDEN_RANGES: List<Pair<String, IntRange>> = listOf(
            "calibration" to (0x00F000 until 0x010000),
            "the update area" to (0x300000 until 0x400000),
            "the layout header" to (0x000000 until 0x001000),
            "the migration mark" to (0x00E000 until 0x00F000),
        )

        // Layout 3 regions SPI parts may use
        val ALLOWED_PART_REGIONS: List<Pair<String, IntRange>> = listOf(
            "text pack" to (0x090000 until 0x0A0000),
            "dictionary" to (0x0B0000 until 0x0C0000),
            "language packs" to (0x210000 until 0x240000),
            "boot screens" to (0x240000 until 0x280000),
            "fonts" to (0x280000 until 0x2C0000),
        )

        class ValidationException(val problems: List<String>) :
            Exception(problems.joinToString("\n"))

        fun sha256Hex(bytes: ByteArray): String {
            val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
            val sb = StringBuilder(digest.size * 2)
            for (b in digest) sb.append("%02x".format(Locale.US, b.toInt() and 0xFF))
            return sb.toString()
        }

        /** UPD-24 safety check: returns problem string or null if allowed. */
        fun spiTargetProblem(name: String, addr: Int, size: Int, most: Int): String? {
            if (addr < 0 || size <= 0 || most <= 0) return "$name: no valid address and size"
            if (size > most) return "$name: $size bytes, more than its $most"
            val span = maxOf(size, most)
            val endExclusive = addr.toLong() + span.toLong()
            for ((what, range) in FORBIDDEN_RANGES) {
                val a = range.first.toLong()
                val b = range.last.toLong() + 1L
                if (addr.toLong() < b && endExclusive > a) {
                    return "$name: aimed at $what (0x%06X-0x%06X): refused whatever the manifest says".format(
                        Locale.US, addr, endExclusive - 1
                    )
                }
            }
            if (addr % SECTOR != 0) {
                return "$name: 0x%06X is not on a 4 KB sector".format(Locale.US, addr)
            }
            for ((_, range) in ALLOWED_PART_REGIONS) {
                val a = range.first.toLong()
                val b = range.last.toLong() + 1L
                if (addr.toLong() >= a && endExclusive <= b) return null
            }
            return "$name: 0x%06X-0x%06X is outside the layout 3 regions parts may use".format(
                Locale.US, addr, endExclusive - 1
            )
        }

        private fun rotByte(v: Int, nIn: Int, left: Boolean): Int {
            val n = nIn and 7
            val b = v and 0xFF
            if (n == 0) return b
            return if (left) ((b shl n) or (b ushr (8 - n))) and 0xFF
            else ((b ushr n) or (b shl (8 - n))) and 0xFF
        }

        fun expandBtfKey(key: ByteArray): ByteArray {
            require(key.size == 16) { "BTF key must be 16 bytes" }
            val out = ByteArray(128)
            var idx = 0
            for (r in 0 until 8) {
                for (i in 0 until 16) {
                    out[idx++] = rotByte(key[i].toInt(), r, i < 8).toByte()
                }
            }
            return out
        }

        fun cryptBtf(buf: ByteArray, key: ByteArray): ByteArray {
            val ks = expandBtfKey(key)
            val out = buf.copyOf()
            val blocks = (out.size + BLOCK - 1) / BLOCK
            val encEnd = ((blocks - 1).coerceAtLeast(0)) * BLOCK
            for (i in ENC_START until encEnd.coerceAtMost(out.size)) {
                val k = ks[i % 128].toInt() and 0xFF
                val p = out[i].toInt() and 0xFF
                if (p != 0x00 && p != 0xFF && p != k && p != (k xor 0xFF)) {
                    out[i] = (p xor k).toByte()
                }
            }
            return out
        }

        fun unpackBtf(btf: ByteArray): ByteArray {
            if (btf.size < ENC_START) throw IllegalArgumentException("file too short to be a BTF")
            val key = btf.copyOfRange(KEY_OFF, KEY_OFF + 16)
            val plain = cryptBtf(btf, key)
            val img = ByteArray(plain.size - BLOCK)
            System.arraycopy(plain, 0, img, 0, KEY_OFF)
            System.arraycopy(plain, ENC_START, img, KEY_OFF, plain.size - ENC_START)
            return img
        }

        fun checkImage(img: ByteArray, limit: Int = BOOT_MAX): List<String> {
            val errs = ArrayList<String>()
            if (img.size < MODEL_OFF_BOOT + MODEL_TAG.size) {
                return listOf("image is only ${img.size} bytes")
            }
            val bb = ByteBuffer.wrap(img, 0, 8).order(ByteOrder.LITTLE_ENDIAN)
            val sp = bb.int.toLong() and 0xFFFFFFFFL
            val reset = bb.int.toLong() and 0xFFFFFFFFL
            if ((sp and 0x2FFE0000L) != 0x20000000L) {
                errs.add("initial SP 0x%08x fails the bootloader's check".format(Locale.US, sp))
            }
            val resetEven = reset and 1L.inv()
            if ((reset and 1L) == 0L || resetEven < APP_BASE || resetEven >= APP_BASE + img.size.toLong()) {
                errs.add("reset vector 0x%08x is not a Thumb address inside the image".format(Locale.US, reset))
            }
            if (!img.copyOfRange(MODEL_OFF, MODEL_OFF + MODEL_TAG.size).contentEquals(MODEL_TAG)) {
                errs.add("no model tag 'RT-950      ' at 0x3E0")
            }
            if (!img.copyOfRange(MODEL_OFF_BOOT, MODEL_OFF_BOOT + MODEL_TAG.size).contentEquals(MODEL_TAG)) {
                errs.add("no model tag 'RT-950      ' at 0x7E0")
            }
            if (img.size > limit) {
                errs.add("image is ${img.size} bytes; over $limit would run past MCU flash")
            }
            return errs
        }

        private data class PartHeader(val magic: String, val fmt: Int, val build: String, val bodyLen: Int, val crc: Long)

        private fun parsePartHeader(b: ByteArray): PartHeader? {
            if (b.size < PART_HEADER) return null
            val magic = String(b, 0, 4, StandardCharsets.ISO_8859_1)
            val bb = ByteBuffer.wrap(b, 4, PART_HEADER - 4).order(ByteOrder.LITTLE_ENDIAN)
            val fmt = bb.short.toInt() and 0xFFFF
            bb.short // reserved
            val buildBytes = ByteArray(16)
            bb.get(buildBytes)
            val zeroIdx = buildBytes.indexOf(0.toByte()).let { if (it < 0) 16 else it }
            val build = String(buildBytes, 0, zeroIdx, StandardCharsets.ISO_8859_1)
            val bodyLen = bb.int
            val crc = bb.int.toLong() and 0xFFFFFFFFL
            return PartHeader(magic, fmt, build, bodyLen, crc)
        }

        /**
         * Parse and fully validate a `.ffw` archive from raw bytes.
         * Throws [ValidationException] on any integrity, format, model, image, or UPD-24 violation.
         */
        fun parseAndValidate(rawBytes: ByteArray, sourceLabel: String = "firmware.ffw"): FfwPackage {
            val entries = LinkedHashMap<String, ByteArray>()
            var firstEntryName: String? = null
            var firstEntryMethod: Int = -1
            try {
                ZipInputStream(ByteArrayInputStream(rawBytes)).use { zis ->
                    var entry: ZipEntry? = zis.nextEntry
                    while (entry != null) {
                        if (firstEntryName == null) {
                            firstEntryName = entry.name
                            firstEntryMethod = entry.method
                        }
                        val baos = ByteArrayOutputStream()
                        val buf = ByteArray(8192)
                        while (true) {
                            val n = zis.read(buf)
                            if (n <= 0) break
                            baos.write(buf, 0, n)
                        }
                        entries[entry.name] = baos.toByteArray()
                        zis.closeEntry()
                        entry = zis.nextEntry
                    }
                }
            } catch (e: Exception) {
                throw ValidationException(listOf("not a valid .ffw zip archive (${e.message})"))
            }

            if (firstEntryName != "manifest.json" || (firstEntryMethod != ZipEntry.STORED && firstEntryMethod != -1)) {
                throw ValidationException(listOf("not a .ffw file: first entry must be manifest.json (stored)"))
            }
            val manifestBytes = entries["manifest.json"]
                ?: throw ValidationException(listOf("manifest.json missing"))

            @Suppress("UNCHECKED_CAST")
            val m = try {
                MiniJson.parse(String(manifestBytes, StandardCharsets.UTF_8)) as? Map<String, Any?>
                    ?: throw IllegalArgumentException("root must be object")
            } catch (e: Exception) {
                throw ValidationException(listOf("manifest.json isn't valid JSON (${e.message})"))
            }

            val problems = ArrayList<String>()
            val fmt = (m["format"] as? String).orEmpty()
            if (fmt != FORMAT) {
                throw ValidationException(listOf("format '$fmt': this flasher reads $FORMAT"))
            }
            val model = (m["model"] as? String).orEmpty()
            if (model != MODEL) {
                problems.add("for model '$model', not this radio ($MODEL)")
            }
            val version = (m["version"] as? String) ?: "?"
            val build = (m["build"] as? String) ?: "?"
            val kind = (m["kind"] as? String) ?: "?"
            val layout = (m["layout"] as? Number)?.toInt() ?: 0
            val signed = entries.containsKey("manifest.minisig")

            @Suppress("UNCHECKED_CAST")
            val filesArr = m["files"] as? List<Any?>
            if (filesArr == null || filesArr.isEmpty()) {
                throw ValidationException(listOf("no files listed in manifest.json"))
            }

            val listed = HashSet<String>(listOf("manifest.json", "manifest.minisig"))
            var firmwareBtf: ByteArray? = null
            val parts = ArrayList<SpiPart>()

            for (item in filesArr) {
                @Suppress("UNCHECKED_CAST")
                val f = item as? Map<String, Any?> ?: continue
                val name = (f["file"] as? String) ?: "?"
                val target = (f["target"] as? String).orEmpty()
                val expectedSize = (f["size"] as? Number)?.toInt() ?: -1
                val expectedSha = ((f["sha256"] as? String).orEmpty()).lowercase(Locale.US)
                val maxBytes = (f["max"] as? Number)?.toInt() ?: 0
                listed.add(name)

                val data = entries[name]
                if (data == null) {
                    problems.add("$name: in the manifest, not in the file")
                    continue
                }
                if (data.size != expectedSize || sha256Hex(data) != expectedSha) {
                    problems.add("$name: size or SHA-256 doesn't match the manifest (corrupted file)")
                    continue
                }
                when (target) {
                    "mcu" -> {
                        if (name != "firmware.btf" || data.size > maxBytes || data.size > BTF_MAX) {
                            problems.add("$name: not an MCU image this bootloader takes")
                        } else {
                            firmwareBtf = data
                        }
                    }
                    "spi" -> {
                        val addr = (f["addr"] as? Number)?.toInt() ?: -1
                        val why = spiTargetProblem(name, addr, data.size, maxBytes)
                        if (why != null) {
                            problems.add(why)
                            continue
                        }
                        val hdr = parsePartHeader(data)
                        if (hdr == null || hdr.fmt != PART_FORMAT || hdr.build != build || hdr.bodyLen + PART_HEADER != data.size) {
                            problems.add("$name: part header doesn't match build ($build)")
                        } else {
                            parts.add(SpiPart(name, addr, maxBytes, data))
                        }
                    }
                    else -> problems.add("$name: unknown target '$target'")
                }
            }

            val extra = entries.keys.filter { it !in listed }.sorted()
            if (extra.isNotEmpty()) {
                problems.add("unlisted files in archive: ${extra.joinToString(", ")}")
            }
            val btf = firmwareBtf
            if (btf == null) {
                problems.add("no firmware.btf in manifest")
                throw ValidationException(problems)
            }
            val img = try {
                unpackBtf(btf)
            } catch (e: Exception) {
                problems.add("firmware.btf unpack failed: ${e.message}")
                throw ValidationException(problems)
            }
            problems.addAll(checkImage(img, BOOT_MAX))

            if (problems.isNotEmpty()) {
                throw ValidationException(problems)
            }
            return FfwPackage(
                sourceLabel = sourceLabel,
                version = version,
                build = build,
                kind = kind,
                model = model,
                layout = layout,
                signed = signed,
                firmwareBtf = btf,
                unpackedImage = img,
                spiParts = parts,
            )
        }
    }
}

/** Tiny pure-Kotlin JSON parser so `.ffw` manifest parsing works identically on Android and host JVM unit tests. */
private class MiniJson(private val s: String) {
    private var i = 0

    companion object {
        fun parse(text: String): Any? = MiniJson(text).run {
            val v = readValue()
            skipWs()
            if (i != s.length) throw IllegalArgumentException("trailing garbage at $i")
            v
        }
    }

    private fun skipWs() {
        while (i < s.length && s[i] in " \t\r\n") i++
    }

    private fun readValue(): Any? {
        skipWs()
        if (i >= s.length) throw IllegalArgumentException("unexpected EOF")
        return when (s[i]) {
            '{' -> readObject()
            '[' -> readArray()
            '"' -> readString()
            't' -> { expect("true"); true }
            'f' -> { expect("false"); false }
            'n' -> { expect("null"); null }
            else -> readNumber()
        }
    }

    private fun expect(lit: String) {
        if (!s.startsWith(lit, i)) throw IllegalArgumentException("expected $lit at $i")
        i += lit.length
    }

    private fun readObject(): Map<String, Any?> {
        i++ // '{'
        skipWs()
        val out = LinkedHashMap<String, Any?>()
        if (i < s.length && s[i] == '}') { i++; return out }
        while (true) {
            skipWs()
            if (i >= s.length || s[i] != '"') throw IllegalArgumentException("expected key at $i")
            val k = readString()
            skipWs()
            if (i >= s.length || s[i] != ':') throw IllegalArgumentException("expected ':' at $i")
            i++
            out[k] = readValue()
            skipWs()
            if (i >= s.length) throw IllegalArgumentException("unterminated object")
            when (s[i]) {
                ',' -> i++
                '}' -> { i++; return out }
                else -> throw IllegalArgumentException("expected ',' or '}' at $i")
            }
        }
    }

    private fun readArray(): List<Any?> {
        i++ // '['
        skipWs()
        val out = ArrayList<Any?>()
        if (i < s.length && s[i] == ']') { i++; return out }
        while (true) {
            out.add(readValue())
            skipWs()
            if (i >= s.length) throw IllegalArgumentException("unterminated array")
            when (s[i]) {
                ',' -> i++
                ']' -> { i++; return out }
                else -> throw IllegalArgumentException("expected ',' or ']' at $i")
            }
        }
    }

    private fun readString(): String {
        i++ // '"'
        val sb = StringBuilder()
        while (i < s.length) {
            val ch = s[i++]
            when (ch) {
                '"' -> return sb.toString()
                '\\' -> {
                    if (i >= s.length) throw IllegalArgumentException("bad escape")
                    when (val e = s[i++]) {
                        '"', '\\', '/' -> sb.append(e)
                        'b' -> sb.append('\b')
                        'f' -> sb.append('\u000C')
                        'n' -> sb.append('\n')
                        'r' -> sb.append('\r')
                        't' -> sb.append('\t')
                        'u' -> {
                            val hex = s.substring(i, i + 4)
                            i += 4
                            sb.append(hex.toInt(16).toChar())
                        }
                        else -> throw IllegalArgumentException("unknown escape \\$e")
                    }
                }
                else -> sb.append(ch)
            }
        }
        throw IllegalArgumentException("unterminated string")
    }

    private fun readNumber(): Number {
        val start = i
        if (i < s.length && s[i] == '-') i++
        while (i < s.length && s[i] in '0'..'9') i++
        var isFloat = false
        if (i < s.length && s[i] == '.') { isFloat = true; i++; while (i < s.length && s[i] in '0'..'9') i++ }
        if (i < s.length && (s[i] == 'e' || s[i] == 'E')) {
            isFloat = true; i++
            if (i < s.length && (s[i] == '+' || s[i] == '-')) i++
            while (i < s.length && s[i] in '0'..'9') i++
        }
        val tok = s.substring(start, i)
        if (tok.isEmpty()) throw IllegalArgumentException("expected number at $start")
        return if (isFloat) tok.toDouble() else tok.toLong()
    }
}
