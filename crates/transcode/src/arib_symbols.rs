//! M6.1126: the characters of Japanese captions beyond JIS X 0208: rows 85 to 94 of the Kanji set (and of the set of
//! additional symbols), signs for traffic, weather and television programmes among them.
//!
//! From ARIB STD-B24 V6.4-E1, volume 1 part 2, 7.1 (free on ARIB's site): the numbers of each character are those of Table
//! 7-19, and those that only have a private number there are written as what Tables 7-10 and 7-11 show: the Kanji by their
//! numbers in ISO/IEC 10646 (Table 7-11), a letter in a box in brackets (`[字]`), an instrument as it is drawn (`(vn)`).

/// The mark for a character that cannot be told (the geta mark, which printers put for a type they did not have).
pub(crate) const UNKNOWN: char = '〓';

/// Each row as far as it has characters; [`UNKNOWN`] for a cell with none, or with one of [`WRITTEN_OUT`].
const ROWS: [(u8, &str); 7] = [
    (
        85,
        "㐂𠅘份仿侚俉傜儞冼㔟匇卡卬詹𠮷呍咖咜咩唎啊噲囤圳圴塚墀姤娣婕寬﨑㟢庬弴彅德怗恵愰昤曈曙曺曻桒鿄椑椻橅檑櫛𣏌𣏾𣗄毱泠洮海涿淊淸渚潞濹灤𤋮𤋮煇燁爀玟玨珉珖琛琡琢琦琪琬琹瑋㻚畵疁睲䂓磈磠祇禮鿆䄃",
    ),
    (
        86,
        "鿅秚稞筿簱䉤綋羡脘脺舘芮葛蓜蓬蕙藎蝕蟬蠋裵角諶跎辻迶郝鄧鄭醲鈳銈錡鍈閒雞餃饀髙鯖鷗麴麵",
    ),
    (
        90,
        "⛌⛍❗⛏⛐⛑〓⛒⛕⛓⛔〓〓〓〓〓〓〓〓⛖⛗⛘⛙⛚⛛⛜⛝⛞⛟⛠⛡⭕㉈㉉㉊㉋㉌㉍㉎㉏〓〓〓〓⒑⒒⒓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓⬛⬤〓〓〓〓〓⚿〓〓〓〓〓〓〓〓〓〓〓㊙〓",
    ),
    (
        91,
        "⛣⭖⭗⭘⭙☓㊋〒⛨㉆㉅⛩࿖⛪⛫⛬♨⛭⛮⛯⚓✈⛰⛱⛲⛳⛴⛵〓ⒹⓈ⛶〓〓〓〓〓⛷⛸⛹⛺〓☎⛻⛼⛽⛾〓⛿",
    ),
    (
        92,
        "➡⬅⬆⬇⬯⬮年月日円㎡㎥㎝㎠㎤〓⒈⒉⒊⒋⒌⒍⒎⒏⒐氏副元故前新〓〓〓〓〓〓〓〓〓〓㈳㈶㈲㈱㈹㉄▶◀〖〗⟐²³〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓ⓇⒸ㉇〓〓℻",
    ),
    (
        93,
        "㈪㈫㈬㈭㈮㈯㈰㈷㍾㍽㍼㍻№℡〶⚾〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓ℓ㎏㎐㏊㎞㎢㍱〓〓½↉⅓⅔¼¾⅕⅖⅗⅘⅙⅚⅐⅛⅑⅒☀☁☂⛄☖☗⛉⛊♦♥♣♠⛋⨀‼⁉⛅☔⛆☃⛇⚡⛈〓⚞⚟♬☎",
    ),
    (
        94,
        "ⅠⅡⅢⅣⅤⅥⅦⅧⅨⅩⅪⅫ⑰⑱⑲⑳⑴⑵⑶⑷⑸⑹⑺⑻⑼⑽⑾⑿㉑㉒㉓㉔〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓〓㉕㉖㉗㉘㉙㉚①②③④⑤⑥⑦⑧⑨⑩⑪⑫⑬⑭⑮⑯❶❷❸❹❺❻❼❽❾❿⓫⓬㉛",
    ),
];

/// What is written with more than one character: the row, the first cell, and each cell's.
const WRITTEN_OUT: [(u8, u8, &[&str]); 16] = [
    (90, 16, &["[P]", "[P]"]),
    (
        90,
        48,
        &[
            "[HV]", "[SD]", "[P]", "[W]", "[MV]", "[手]", "[字]", "[双]", "[デ]", "[S]", "[二]",
            "[多]", "[解]", "[SS]", "[B]", "[N]",
        ],
    ),
    (90, 66, &["[天]", "[交]", "[映]", "[無]", "[料]"]),
    (
        90,
        72,
        &[
            "[前]", "[後]", "[再]", "[新]", "[初]", "[終]", "[生]", "[販]", "[声]", "[吹]", "[PPV]",
        ],
    ),
    (90, 84, &["ほか"]),
    (91, 29, &["[H]"]),
    (91, 33, &["[P]", "[IC]", "[SA]", "[PA]", "[J]"]),
    (91, 42, &["[L]"]),
    (91, 48, &["[M]"]),
    (92, 16, &["0."]),
    (
        92,
        32,
        &["0,", "1,", "2,", "3,", "4,", "5,", "6,", "7,", "8,", "9,"],
    ),
    (
        92,
        55,
        &[
            "(CD)", "(vn)", "(ob)", "(cb)", "(ce", "mb)", "(hp)", "(br)", "(p)", "(s)", "(ms)",
            "(t)", "(bs)", "(b)", "(tb)", "(tp)", "(ds)", "(ag)", "(eg)", "(vo)", "(fl)", "(ke",
            "y)", "(sa", "x)", "(sy", "n)", "(or", "g)", "(pe", "r)",
        ],
    ),
    (92, 89, &["DJ", "[演]"]),
    (
        93,
        17,
        &[
            "〔本〕",
            "〔三〕",
            "〔二〕",
            "〔安〕",
            "〔点〕",
            "〔打〕",
            "〔盗〕",
            "〔勝〕",
            "〔敗〕",
            "〔S〕",
            "[投]",
            "[捕]",
            "[一]",
            "[二]",
            "[三]",
            "[遊]",
            "[左]",
            "[中]",
            "[右]",
            "[指]",
            "[走]",
            "[打]",
        ],
    ),
    (
        94,
        33,
        &[
            "(A)", "(B)", "(C)", "(D)", "(E)", "(F)", "(G)", "(H)", "(I)", "(J)", "(K)", "(L)",
            "(M)",
        ],
    ),
    (
        94,
        46,
        &[
            "(N)", "(O)", "(P)", "(Q)", "(R)", "(S)", "(T)", "(U)", "(V)", "(W)", "(X)", "(Y)",
            "(Z)",
        ],
    ),
];

/// The character in `cell` (from 1) of `row`, 85 to 94; `None` when there is none.
pub(crate) fn symbol(row: u8, cell: u8) -> Option<String> {
    let written = WRITTEN_OUT.iter().find_map(|(own, first, texts)| {
        let at = cell.checked_sub(*first).filter(|_| *own == row)?;
        texts.get(usize::from(at))
    });
    if let Some(text) = written {
        return Some((*text).to_owned());
    }
    let (_, characters) = ROWS.iter().find(|(own, _)| *own == row)?;
    let at = usize::from(cell.checked_sub(1)?);
    let found = characters.chars().nth(at)?;
    (found != UNKNOWN).then(|| found.to_string())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// Cells of each row where the standard's table has them, at their ends and beside the empty ones above all.
    #[test]
    fn characters_are_where_the_standard_has_them() {
        for (row, cell, text) in [
            (85, 1, "\u{3402}"),
            (85, 2, "\u{20158}"),
            (85, 15, "\u{20BB7}"),
            (85, 94, "\u{4103}"),
            (86, 43, "\u{9EB5}"),
            (90, 1, "\u{26CC}"),
            (90, 8, "\u{26D2}"),
            (90, 20, "\u{26D6}"),
            (90, 45, "\u{2491}"),
            (90, 48, "[HV]"),
            (90, 54, "[字]"),
            (90, 63, "[N]"),
            (90, 64, "\u{2B1B}"),
            (90, 82, "[PPV]"),
            (90, 83, "\u{3299}"),
            (90, 84, "ほか"),
            (91, 8, "〒"),
            (91, 49, "\u{26FF}"),
            (92, 1, "\u{27A1}"),
            (92, 7, "年"),
            (92, 31, "新"),
            (92, 41, "9,"),
            (92, 42, "\u{3233}"),
            (92, 85, "r)"),
            (92, 91, "\u{213B}"),
            (93, 16, "\u{26BE}"),
            (93, 38, "[打]"),
            (93, 39, "\u{2113}"),
            (93, 48, "½"),
            (93, 90, "\u{266C}"),
            (93, 91, "\u{260E}"),
            (94, 32, "\u{3254}"),
            (94, 58, "(Z)"),
            (94, 93, "\u{325B}"),
        ] {
            assert_eq!(symbol(row, cell).as_deref(), Some(text), "{row}-{cell}");
        }
        let none = [
            (84, 1),
            (87, 1),
            (86, 44),
            (90, 7),
            (90, 12),
            (90, 44),
            (93, 46),
            (93, 87),
        ];
        for (row, cell) in none.into_iter().chain([(90, 85), (94, 94), (90, 0)]) {
            assert_eq!(symbol(row, cell), None, "{row}-{cell}");
        }
        // Every empty cell of a row has one of these or is empty in the standard: eleven of row 90, three of row 93.
        let empty = |row, cells: u8| {
            (1..=cells)
                .filter(|cell| symbol(row, *cell).is_none())
                .count()
        };
        assert_eq!(empty(90, 84), 11);
        assert_eq!(empty(92, 91), 0);
        assert_eq!(empty(93, 91), 3);
        assert_eq!(empty(94, 93), 0);
    }
}
