package main

import (
	"context"
	"flag"
	"log"
	"os"

	"github.com/georgri/pik_tg_bot/pkg/downloader"
	"github.com/georgri/pik_tg_bot/pkg/telegrambot"
)

func main() {
	a101Snapshot := flag.String("a101-snapshot", "", "Check the A101 apartment feed once, storing state in this JSON file (no Telegram)")
	flag.Parse()
	if *a101Snapshot != "" {
		if err := runA101(context.Background(), *a101Snapshot, os.Stdout, downloader.FetchA101); err != nil {
			log.Fatal(err)
		}
		return
	}
	telegrambot.RunForever()
}
