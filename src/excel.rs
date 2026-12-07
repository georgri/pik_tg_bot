use crate::{model::Flat, view::settlement_quarter};
use anyhow::Result;
use chrono::Utc;
use rust_xlsxwriter::{Format, Workbook};
use tempfile::NamedTempFile;

pub const MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

pub struct Document {
    pub file: NamedTempFile,
    pub name: String,
    pub caption: String,
}

pub fn export(slug: &str, project: &str, flats: &[&Flat]) -> Result<Document> {
    let file = NamedTempFile::new()?;
    let mut book = Workbook::new();
    let sheet = book.add_worksheet_with_constant_memory();
    sheet.set_name("Квартиры")?;
    sheet.set_freeze_panes(1, 0)?;
    let header = Format::new().set_bold().set_background_color("#E6EFF5");
    let rubles = Format::new().set_num_format("#,##0");
    let fractional_rubles = Format::new().set_num_format("#,##0.00");
    let area = Format::new().set_num_format("0.00");
    let percentage = Format::new().set_num_format("+0.0%;-0.0%;0.0%");
    let mut columns = vec![
        ("ID квартиры", 16),
        ("ЖК", 30),
        ("Корпус", 20),
        ("Комнаты", 14),
        ("Площадь, м²", 16),
        ("Этаж", 10),
        ("Цена, ₽", 20),
        ("₽/м²", 17),
        ("Отклонение от средней", 27),
        ("Отделка", 26),
        ("Срок по каталогу", 19),
        ("Статус", 16),
        ("Карточка", 18),
        ("Вид лота", 18),
    ];
    let samolet = slug.starts_with("samolet_");
    let mrgroup = slug.starts_with("mrgroup_");
    let fsk = slug.starts_with("fsk_");
    let vesper = slug.starts_with("vesper_");
    let has_flat_numbers = samolet || mrgroup || fsk || vesper
        || slug.starts_with("stone_") || slug.starts_with("sezar_");
    if samolet || mrgroup || fsk {
        columns[12] = (
            if samolet {
                "Карточка Самолёта"
            } else if mrgroup {
                "Карточка MR Group"
            } else {
                "Карточка ФСК"
            },
            22,
        );
    } else if vesper {
        columns[12] = ("Планировка квартиры", 24);
    }
    if has_flat_numbers {
        columns.push(("Номер квартиры", 20));
    }
    for (col, (label, width)) in columns.iter().enumerate() {
        sheet.set_column_width(col as u16, *width)?;
        sheet.write_string_with_format(0, col as u16, *label, &header)?;
    }
    sheet.autofilter(
        0,
        0,
        u32::try_from(flats.len())?,
        (columns.len() - 1) as u16,
    )?;
    for (index, f) in flats.iter().enumerate() {
        let r = u32::try_from(index + 1)?;
        sheet.write_string(
            r,
            0,
            if f.source_id.is_empty() {
                f.id.to_string()
            } else {
                f.source_id.clone()
            },
        )?;
        if has_flat_numbers {
            sheet.write_string(r, 14, &f.listing_number)?;
        }
        sheet.write_string(r, 1, project)?;
        sheet.write_string(r, 2, &f.bulk_name)?;
        match f.rooms {
            crate::model::FOUR_OR_MORE_ROOMS => sheet.write_string(r, 3, "4+")?,
            -1 => sheet.write_string(r, 3, "Студия")?,
            0 => sheet.write_string(r, 3, "Не указано")?,
            rooms => sheet.write_number(r, 3, rooms)?,
        };
        sheet.write_number_with_format(r, 4, f.area, &area)?;
        sheet.write_number(r, 5, f.floor)?;
        if f.price > 0 {
            sheet.write_number_with_format(
                r,
                6,
                f.amount(),
                if f.kopecks == 0 {
                    &rubles
                } else {
                    &fractional_rubles
                },
            )?;
        }
        if f.price > 0 && f.area > 0. {
            sheet.write_number_with_format(r, 7, f.amount() / f.area, &rubles)?;
            if f.average_price > 0 {
                sheet.write_number_with_format(r, 8, f.deviation() / 100., &percentage)?;
            }
        }
        sheet.write_string(r, 9, f.finish_display())?;
        sheet.write_string(r, 10, settlement_quarter(f))?;
        sheet.write_string(r, 11, &f.status)?;
        sheet.write_url_with_text(r, 12, f.listing().as_ref(), "Открыть")?;
        sheet.write_string(
            r,
            13,
            if f.is_apartment {
                "Апартаменты"
            } else {
                "Квартира"
            },
        )?;
    }
    book.save(file.path())?;
    Ok(Document {
        file,
        name: format!("{slug}-{}.xlsx", Utc::now().format("%Y-%m-%d")),
        caption: format!("{project}\nКвартир в выгрузке — {}", flats.len()),
    })
}
