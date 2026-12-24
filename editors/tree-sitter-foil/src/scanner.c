// Finds where lines and blocks end. Everything else is in `grammar.js`.
#include "tree_sitter/array.h"
#include "tree_sitter/parser.h"

enum Token { NEWLINE, INDENT, DEDENT };

typedef Array(uint16_t) Widths;

void *tree_sitter_foil_external_scanner_create(void) {
  Widths *widths = ts_calloc(1, sizeof(Widths));
  array_init(widths);
  return widths;
}

void tree_sitter_foil_external_scanner_destroy(void *payload) {
  Widths *widths = payload;
  array_delete(widths);
  ts_free(widths);
}

unsigned tree_sitter_foil_external_scanner_serialize(void *payload, char *buffer) {
  Widths *widths = payload;
  size_t size = widths->size * sizeof(uint16_t);
  if (size > TREE_SITTER_SERIALIZATION_BUFFER_SIZE) return 0;
  if (size > 0) memcpy(buffer, widths->contents, size);
  return size;
}

void tree_sitter_foil_external_scanner_deserialize(void *payload, const char *buffer, unsigned length) {
  Widths *widths = payload;
  array_clear(widths);
  if (length > 0) {
    array_reserve(widths, length / sizeof(uint16_t));
    memcpy(widths->contents, buffer, length);
    widths->size = length / sizeof(uint16_t);
  }
}

bool tree_sitter_foil_external_scanner_scan(void *payload, TSLexer *lexer, const bool *valid) {
  Widths *widths = payload;
  if (valid[NEWLINE]) {
    while (lexer->lookahead == ' ' || lexer->lookahead == '\r') lexer->advance(lexer, true);
    if (lexer->lookahead == '\n' || lexer->eof(lexer)) {
      if (!lexer->eof(lexer)) lexer->advance(lexer, false);
      lexer->mark_end(lexer);
      lexer->result_symbol = NEWLINE;
      return true;
    }
    return false;
  }
  if (!valid[INDENT] && !valid[DEDENT]) return false;

  // Looks past empty lines and comments, but consumes nothing.
  lexer->mark_end(lexer);
  uint16_t width = 0;
  for (;;) {
    if (lexer->eof(lexer)) {
      width = 0;
      break;
    }
    if (lexer->lookahead == ' ') {
      width++;
      lexer->advance(lexer, false);
    } else if (lexer->lookahead == '\n' || lexer->lookahead == '\r') {
      width = 0;
      lexer->advance(lexer, false);
    } else if (lexer->lookahead == '/') {
      while (!lexer->eof(lexer) && lexer->lookahead != '\n') lexer->advance(lexer, false);
    } else {
      break;
    }
  }
  uint16_t current = widths->size > 0 ? *array_back(widths) : 0;
  if (valid[INDENT] && width > current) {
    // Deeper than any file that compiles.
    if (widths->size >= 500) return false;
    array_push(widths, width);
    lexer->result_symbol = INDENT;
    return true;
  }
  if (valid[DEDENT] && width < current) {
    (void)array_pop(widths);
    lexer->result_symbol = DEDENT;
    return true;
  }
  return false;
}
