"""Models of the Java originals, transliterated by reading them."""
import importlib.util
import pathlib
import re
import sys

sys.dont_write_bytecode = True
B = pathlib.Path("/home/bob/.cache/tessera-ready/b5")


def port(id):
    s = importlib.util.spec_from_file_location("p_" + re.sub(r"\W", "_", id), B / "python" / id / "port.py")
    m = importlib.util.module_from_spec(s)
    sys.modules[s.name] = m
    s.loader.exec_module(m)
    return m


# Character.isWhitespace
WS = set("\t\n\v\f\r\x1c\x1d\x1e\x1f \u1680\u2000\u2001\u2002\u2003\u2004\u2005\u2006\u2008\u2009\u200a\u2028\u2029\u205f\u3000")
P = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~"


def ltrim(w):
    i = 0
    while i < len(w) and w[i] in WS:
        i += 1
    return w[i:] if 0 < i < len(w) else w


def isw(s):
    return all(c in WS for c in s)


def wrap(text, maxw, extra, hyph, brk):
    """WordWrap.wordWrap"""
    out = []
    line = word = ""
    broken = prev = False

    def both():
        s = line + word
        i = len(s) - 1
        while i > 0 and s[i] in WS:
            i -= 1
        return i + 1

    def write_broken(word):
        if hyph and len(word) > 2 and not isw(word[:-2]):
            out.extend([word[:-2], "-", "\n"])
            return word[-2:]
        if not isw(word[:-1]):
            out.append(word[:-1])
        out.append("\n")
        return word[-1:]

    for ch in text:
        if ch == "\n":
            line += word
            if len(line) > maxw:
                while line and line[-1] in WS:
                    line = line[:-1]
            if not isw(line):
                out.append(line)
            out.append("\n")
            word = line = ""
            broken = False
        elif ch == "\r":
            pass
        elif (ch.isalpha() or ch in extra) and not prev:
            word += ch
            if broken and not line:
                word = ltrim(word)
            if both() > maxw:
                if line:
                    out.extend([line, "\n"])
                    line = ""
                    word = ltrim(word)
                    if len(word) > maxw and brk:
                        word = write_broken(word)
                    else:
                        broken = True
                elif brk:
                    word = write_broken(word)
                else:
                    broken = True
        else:
            if word and not isw(word):
                line += word
                word = ""
                if broken:
                    line = ltrim(line)
            word += ch
            if both() > maxw:
                if not line:
                    raise ValueError
                if not isw(line):
                    out.extend([line, "\n"])
                line = ""
                broken = True
        prev = ch in P and ch not in extra
    if line:
        s = line + word
        out.append(ltrim(s) if broken else s)
    else:
        if broken:
            word = ltrim(word)
        if not isw(word):
            out.append(word)
    return "".join(out)


def cont(x):
    return x & 0xC0 == 0x80


def java_decode(b):
    """The JDK UTF-8 decoder at end of input: text, malformed length (0 at the end), offset."""
    i = 0
    n = len(b)
    o = ""
    while i < n:
        c = b[i]
        r = n - i
        if c < 0x80:
            size = 1
        elif 0xC2 <= c <= 0xDF:
            if r < 2 or not cont(b[i + 1]):
                return o, 1, i
            size = 2
        elif 0xE0 <= c <= 0xEF:
            if r > 1 and ((c == 0xE0 and b[i + 1] & 0xE0 == 0x80) or not cont(b[i + 1])):
                return o, 1, i
            if r < 3:
                return o, r, i
            if not cont(b[i + 2]):
                return o, 2, i
            if c == 0xED and b[i + 1] >= 0xA0:
                return o, 3, i
            size = 3
        elif 0xF0 <= c <= 0xF4:
            if r > 1 and (
                (c == 0xF0 and not 0x90 <= b[i + 1] <= 0xBF)
                or (c == 0xF4 and b[i + 1] & 0xF0 != 0x80)
                or not cont(b[i + 1])
            ):
                return o, 1, i
            if r > 2 and not cont(b[i + 2]):
                return o, 2, i
            if r < 4:
                return o, r, i
            if not cont(b[i + 3]):
                return o, 3, i
            size = 4
        else:
            return o, 1, i
        o += b[i : i + size].decode()
        i += size
    return o, 0, n


def percent_plus_decode(s):
    """jwarc URIs.percentPlusDecode"""
    s = s.replace("+", " ")
    out = ""
    i = 0
    hexa = "0123456789abcdefABCDEF"
    while i < len(s):
        if s[i] == "%":
            bb = b""
            while i + 2 < len(s) and s[i] == "%" and s[i + 1] in hexa and s[i + 2] in hexa:
                bb += bytes([int(s[i + 1 : i + 3], 16)])
                i += 3
            while bb:
                text, size, at = java_decode(bb)
                out += "".join(f"%{x:02x}" for x in bb[at : at + size]) + text
                bb = bb[at + size :]
        if i < len(s):
            out += s[i]
        i += 1
    return out


def br(src):
    """markedj INLINE_BR with Java's ASCII white space and end-of-line rule."""
    m = re.match(r"( {2,}|\\)\n(?!(?a:\s*)[\x85\u2028\u2029]?\Z)", src)
    return [m[0], m[1]] if m else []
