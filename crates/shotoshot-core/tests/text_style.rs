use shotoshot_core::{Editor, Point, Shape, TextSpec};

#[test]
fn committing_new_text_uses_draft_color_and_one_undo() {
    let mut editor = Editor::default();
    let color = [40, 90, 180];
    let id = editor
        .add_text(
            Point { x: 5., y: 8. },
            "é😀".into(),
            TextSpec::measured(Point { x: 60., y: 30. }).color(color),
        )
        .unwrap();
    let object = editor.objects()[0].clone();
    assert_eq!(object.id, id);
    assert_eq!(object.style.color, color);
    assert_eq!(object.style.width, editor.style.width);
    editor.undo();
    assert!(editor.objects().is_empty());
    editor.redo();
    assert_eq!(editor.objects(), &[object]);
}

#[test]
fn text_and_color_commit_together_preserving_other_style_fields() {
    let mut editor = Editor::default();
    editor.style.width = 7.;
    editor.add_text(
        Point { x: 5., y: 8. },
        "Original".into(),
        TextSpec::default(),
    );
    let original = editor.objects()[0].clone();
    editor.style.width = 2.;
    let color = [10, 230, 110];
    editor.update_text(
        original.id,
        "Modifié\n日本".into(),
        TextSpec::measured(Point { x: 95., y: 60. }).color(color),
    );
    let edited = editor.objects()[0].clone();
    assert_eq!(edited.style.color, color);
    assert_eq!(edited.style.width, original.style.width);
    assert!(
        matches!(&edited.shape, Shape::Text { size, text, .. } if *size == 24. && text == "Modifié\n日本")
    );
    editor.undo();
    assert_eq!(editor.objects(), &[original]);
    editor.redo();
    assert_eq!(editor.objects(), &[edited]);
    editor.undo();
    editor.undo();
    assert!(editor.objects().is_empty());
}

#[test]
fn letters_keep_their_colours_until_the_text_is_recoloured_whole() {
    use shotoshot_core::{ColorSpan, Label, Shape, Tool};
    let red = ColorSpan {
        start: 0,
        end: 2,
        color: [237, 79, 92],
    };
    let colors_of = |editor: &Editor, index: usize| match &editor.objects()[index].shape {
        Shape::Text { colors, .. } => colors.clone(),
        _ => unreachable!(),
    };
    let mut editor = Editor::default();
    let at = Point { x: 5., y: 8. };
    let id = editor
        .add_text(at, "Hello".into(), TextSpec::default().colors(vec![red]))
        .unwrap();
    assert_eq!(colors_of(&editor, 0), [red]);
    // A retouch that leaves them out keeps them; spans past a shortened text go.
    editor.update_text(id, "Hey".into(), TextSpec::default());
    assert_eq!(colors_of(&editor, 0), [red]);
    editor.update_text(id, "H".into(), TextSpec::default());
    assert!(colors_of(&editor, 0).is_empty());
    editor.update_text(id, "Hello".into(), TextSpec::default().colors(vec![red]));
    // The palette on the selected text recolours it whole, as one undo step.
    editor.select_only(id);
    editor.style.color = [1, 2, 3];
    editor.apply_color();
    assert!(colors_of(&editor, 0).is_empty());
    editor.undo();
    assert_eq!(colors_of(&editor, 0), [red]);
    // So does the bucket.
    editor.tool = Tool::Select;
    editor.style.color = [4, 5, 6];
    editor.fill_at(Point { x: 10., y: 15. }, false);
    assert!(
        colors_of(&editor, 0).is_empty(),
        "the bucket recolours the text"
    );
    // A box keeps its letters when its panel changes colour, not when its ink does.
    let boxed = editor
        .add_text(
            Point { x: 200., y: 200. },
            "Note".into(),
            TextSpec::default()
                .label(Some(Label::Fit))
                .colors(vec![red]),
        )
        .unwrap();
    editor.select_only(boxed);
    editor.apply_color();
    assert_eq!(colors_of(&editor, 1), [red]);
    assert!(editor.apply_ink(Some([9, 9, 9])));
    assert!(colors_of(&editor, 1).is_empty());
}
