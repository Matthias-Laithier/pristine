use super::check_interpolated_logs;
use crate::checks::boundaries::data_flow::common::test_support::{finding_lines, parse_language as parse};
use crate::syntax::{Language, ParsedFile};

fn lines(parsed: &ParsedFile) -> Vec<usize> {
    finding_lines(parsed, check_interpolated_logs)
}

#[test]
fn flags_python_interpolated_messages() {
    let source = "import logging\n\n\
                  logger.info(f\"order {order_id} shipped\")\n\
                  log.warning(\"order %s shipped\" % order_id)\n\
                  logging.error(\"order {} shipped\".format(order_id))\n\
                  self.logger.debug(\"order \" + order_id)\n\
                  logger.log(logging.INFO, f\"order {order_id} shipped\")\n\
                  logger.info(\"order \" f\"{order_id}\")\n\
                  logger.info(\"order \" + order_id + suffix)\n\
                  logger.info(\"order %s shipped\", order_id)\n\
                  logger.info(\"order shipped\", extra={\"order_id\": order_id})\n\
                  logger.info(\"order \" + \"shipped\" + \"!\")\n\
                  print(f\"order {order_id} shipped\")\n\
                  metrics.info(f\"order {order_id} shipped\")\n";
    let parsed = parse("orders.py", source, Language::Python);
    assert_eq!(lines(&parsed), vec![3, 4, 5, 6, 7, 8, 9]);
}

#[test]
fn flags_script_template_and_concatenation_messages() {
    let source = "function report(value) {\n\
                  \x20 console.log(`loaded ${value}`);\n\
                  \x20 logger.info('loaded ' + value);\n\
                  \x20 log.error(`failed ${value}`);\n\
                  \x20 console.log('loaded %s', value);\n\
                  \x20 logger.info({ value }, 'loaded');\n\
                  \x20 logger.info('loaded', { value });\n\
                  \x20 console.info(`constant`);\n\
                  \x20 metrics.log(`metric ${value}`);\n\
                  \x20 console.log(value + count);\n\
                  }\n";
    let parsed = parse("application.ts", source, Language::TypeScript);
    assert_eq!(lines(&parsed), vec![2, 3, 4]);
}

#[test]
fn ignores_constant_messages() {
    let parsed = parse(
        "orders.py",
        "logger.info('order shipped')\nlogger.info('order %s', order)\n",
        Language::Python,
    );
    assert!(lines(&parsed).is_empty());
}
