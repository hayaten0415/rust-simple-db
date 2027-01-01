use std::collections::HashMap;

use rust_simple_db::record::{FieldType, Layout, Schema};

fn course() -> Schema {
    let mut sch = Schema::new();
    sch.add_int_field("cid");
    sch.add_string_field("title", 20);
    sch.add_int_field("deptid");
    sch
}

#[test]
fn fields_are_listed_in_the_order_they_were_added() {
    assert_eq!(course().fields(), ["cid", "title", "deptid"]);
}

#[test]
fn a_schema_knows_which_fields_it_has() {
    let sch = course();

    assert!(sch.has_field("title"));
    assert!(!sch.has_field("name"));
}

#[test]
fn a_schema_remembers_the_type_of_each_field() {
    let sch = course();

    assert_eq!(sch.field_type("cid"), FieldType::Integer);
    assert_eq!(sch.field_type("title"), FieldType::Varchar(20));
}

#[test]
fn a_field_can_be_copied_from_another_schema() {
    let mut sch = Schema::new();

    sch.add("title", &course());

    assert_eq!(sch.fields(), ["title"]);
    assert_eq!(sch.field_type("title"), FieldType::Varchar(20));
}

#[test]
fn all_fields_can_be_copied_from_another_schema() {
    let mut sch = Schema::new();
    sch.add_int_field("sid");

    sch.add_all(&course());

    assert_eq!(sch.fields(), ["sid", "cid", "title", "deptid"]);
    assert_eq!(sch.field_type("deptid"), FieldType::Integer);
}

#[test]
#[should_panic(expected = "no field named")]
fn asking_for_the_type_of_an_unknown_field_panics() {
    course().field_type("name");
}

#[test]
#[should_panic(expected = "already has a field named")]
fn adding_a_field_name_twice_panics() {
    let mut sch = course();

    sch.add_int_field("cid");
}

#[test]
fn the_first_field_comes_right_after_the_in_use_flag() {
    let layout = Layout::new(course());

    assert_eq!(layout.offset("cid"), 4);
}

#[test]
fn each_field_starts_where_the_previous_one_ends() {
    let layout = Layout::new(course());

    assert_eq!(layout.offset("title"), 4 + 4);
    assert_eq!(layout.offset("deptid"), 4 + 4 + (4 + 20));
}

#[test]
fn a_slot_is_the_flag_plus_every_field() {
    let layout = Layout::new(course());

    assert_eq!(layout.slot_size(), 4 + 4 + (4 + 20) + 4);
}

#[test]
fn a_layout_built_from_stored_values_reports_them_unchanged() {
    let offsets = HashMap::from([
        ("cid".to_string(), 40),
        ("title".to_string(), 4),
        ("deptid".to_string(), 44),
    ]);

    let layout = Layout::from_stored(course(), offsets, 100);

    assert_eq!(layout.offset("cid"), 40);
    assert_eq!(layout.offset("title"), 4);
    assert_eq!(layout.slot_size(), 100);
}

#[test]
#[should_panic(expected = "no field named")]
fn asking_for_the_offset_of_an_unknown_field_panics() {
    Layout::new(course()).offset("name");
}
