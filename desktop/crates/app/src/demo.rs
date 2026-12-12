use mirukana_sub_engine::{SubtitleCue, SubtitleTrack};

/// Génère une piste de démonstration 100 % japonaise pour tester immédiatement
/// les furigana, le dictionnaire JitenReader (expressions + kanji) et le mode i+1.
pub fn build_demo_track() -> SubtitleTrack {
    let jp_lines = [
        (0.0, 4.5, "今日から新しい冒険が始まるんだ。"),
        (4.8, 9.5, "魔法はイメージの世界だよ。信じることが大切なんだ。"),
        (9.8, 14.5, "昨日の約束、絶対に忘れないでね！"),
        (14.8, 19.5, "難しい言葉も、毎日少しずつ聞けば分かるようになる。"),
        (19.8, 25.0, "仲間を守るために、俺は最後まで戦う。"),
        (25.3, 30.0, "大丈夫、君の声はちゃんと届いているよ。"),
    ];

    let cues = jp_lines
        .iter()
        .enumerate()
        .map(|(index, &(start_sec, end_sec, text))| SubtitleCue {
            index,
            start_sec,
            end_sec,
            speaker: None,
            text: text.to_string(),
        })
        .collect();

    SubtitleTrack {
        title: "Mirukana Demo (JP)".to_string(),
        cues,
        offset_sec: 0.0,
        is_demo: true,
        is_external: false,
    }
}
