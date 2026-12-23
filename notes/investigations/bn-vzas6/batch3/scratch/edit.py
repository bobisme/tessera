import pathlib
h=pathlib.Path(__file__).resolve().parent; r=h.parent.parent/"ports"
def sub(i,pairs,name):
    s=(r/i/"port.tes").read_text()
    for a,b in pairs:
        assert a in s,(i,a); s=s.replace(a,b)
    (h/"f"/name).write_text(s)
sub("Codec-2",[("written ← map(i ↦ groupAt(state, waiting, i, first + i), seq.range(0, groups))","written ← seq.mapIndexed((i, group) ↦ groupAt(state, bytes.fromSeq(group), first + i), seq.take(groups, getOr(seq.chunks(3, bytes.toSeq(waiting)), [])))"),
 ("groupAt(state: Base64, waiting: Bytes, i: Int, place: Int)","groupAt(state: Base64, group: Bytes, place: Int)"),
 ("encodeGroup(slice(3 × i, 3 × i + 3, waiting), state.urlSafe)","encodeGroup(group, state.urlSafe)")],"alt_codec2.tes")
sub("Lang-5",[("from(4, str)","seq.drop(4, str)"),("from(3, str)","seq.drop(3, str)"),("from(6, str)","seq.drop(6, str)"),("from(1, str)","seq.drop(1, str)"),("from(start: Int, str: String) → String ← slice(start, length(str), str)\n",""),("## A language, country","use std.seq as seq\n\n## A language, country")],"alt_lang5.tes")
